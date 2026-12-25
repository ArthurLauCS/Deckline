//! 目录和每条会话分别加密。目录保存密文长度，记录绑定本次快照和所在位置。
use super::*;
const MAGIC:&[u8]=b"DLWB3\0";
pub(super) const DISK_LIMIT:usize=LIMIT+8*1024*1024;

/// 早先由 DPAPI 直接加密的现场。
pub(super) fn older(data:&[u8])->bool { !crate::protected::current(data.strip_prefix(MAGIC).and_then(|d|d.get(4..)).unwrap_or(data)) }

pub(super) fn encode(text:&str)->io::Result<Vec<u8>> {
    let id=format!("{:?}",unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(io::Error::other)?);
    let mut parts=text.split('\n');
    let mut index=format!("{id}\n{}",parts.next().unwrap());
    let mut body=Vec::new();
    let mut n=0;
    while let Some(row)=parts.next() {
        let bytes=protect(format!("{id}/{n}/{row}").as_bytes(),true)?;
        index.push_str(&format!("\n{}\n{}",bytes.len(),parts.next().ok_or(INVALID)?));
        body.extend(bytes);
        n+=1;
    }
    let header=protect(index.as_bytes(),true)?;
    let mut data=MAGIC.to_vec();
    data.extend((header.len() as u32).to_le_bytes());
    data.extend(header);
    data.extend(body);
    if data.len()>DISK_LIMIT { return Err(too_large()) }
    Ok(data)
}

/// 几条线程一起解开各条会话。会话之间互不依赖，坏掉的留空。
fn open_rows(rows:&[(String,Option<&[u8]>)])->Vec<Option<Json>> {
    use std::sync::{Mutex,atomic::{AtomicUsize,Ordering::Relaxed}};
    let open=|(prefix,bytes):&(String,Option<&[u8]>)|{
        let text=String::from_utf8(protect((*bytes)?,false).ok()?).ok()?;
        let mut j=Json::parse(text.strip_prefix(prefix)?).filter(|j|matches!(j,Json::Obj(_)))?;
        if let Json::Obj(m)=&mut j && let Some(Json::Obj(g))=m.get_mut("gemini") && let Some(Json::Arr(details))=g.get_mut("details") {
            for v in details { if let Json::Arr(row)=v && let Some(Json::Str(s))=row.get_mut(2) { *s=crate::protected::renew(std::mem::take(s)); } }
        }
        Some(j)
    };
    let (next,done)=(AtomicUsize::new(0),Mutex::new(vec![None;rows.len()]));
    std::thread::scope(|s|for _ in 0..rows.len().min(4) {
        s.spawn(||loop {
            let n=next.fetch_add(1,Relaxed);
            let Some(row)=rows.get(n) else { break };
            let j=open(row);
            done.lock().unwrap()[n]=j;
        });
    });
    done.into_inner().unwrap()
}

/// 把解开的会话放回目录里各自的位置。
fn place(j:&mut Json,rows:&mut [Option<Json>]) {
    match j {
        Json::Str(s)=>if let Some(row)=s.strip_prefix('\u{1}').and_then(|n|n.parse::<usize>().ok()).and_then(|n|rows.get_mut(n)) { *j=row.take().unwrap_or(Json::Null); },
        Json::Arr(list)=>for v in list { place(v,rows); },
        Json::Obj(map)=>for v in map.values_mut() { place(v,rows); },
        _=>{}
    }
}

pub(super) fn decode(data:&[u8])->io::Result<(Json,bool)> {
    let mut damaged=false;
    let j=if let Some(data)=data.strip_prefix(MAGIC) {
        let len=u32::from_le_bytes(data.get(..4).ok_or(INVALID)?.try_into().unwrap()) as usize;
        let mut pos=4+len;
        let header=String::from_utf8(protect(data.get(4..pos).ok_or(INVALID)?,false)?).map_err(|_|INVALID)?;
        let mut parts=header.split('\n');
        let id=parts.next().ok_or(INVALID)?;
        let mut text=parts.next().ok_or(INVALID)?.to_owned();
        let mut rows=Vec::new();
        while let Some(length)=parts.next() {
            let end=pos.checked_add(length.parse().map_err(|_|INVALID)?).ok_or(INVALID)?;
            // 先占个位，会话只解析一遍，解开后直接放进来。
            text.push_str(&format!("\"\\u0001{}\"{}",rows.len(),parts.next().ok_or(INVALID)?));
            rows.push((format!("{id}/{}/",rows.len()),data.get(pos..end)));
            pos=end;
        }
        if pos<data.len() { return Err(INVALID.into()) }
        let mut j=Json::parse(&text).ok_or(INVALID)?;
        let mut rows=open_rows(&rows);
        damaged=rows.iter().any(Option::is_none);
        place(&mut j,&mut rows);
        j
    } else {
        Json::parse(&String::from_utf8(protect(data,false)?).map_err(|_|INVALID)?).ok_or(INVALID)?
    };
    if !matches!(j.get("format").u64(),1|2) || j.get("desks").arr().is_empty() { return Err(INVALID.into()) }
    Ok((j,damaged))
}

// 保留槽位下标，防止恢复后的选择、未读标记指向相邻会话。
pub(super) fn isolate(j:&mut Json)->bool {
    fn array<'a>(j:&'a mut Json,key:&str)->Option<&'a mut Vec<Json>> {
        let Json::Obj(m)=j else { return None };
        if let Json::Arr(a)=m.get_mut(key)? { Some(a) } else { None }
    }
    fn clean(draft:&mut Json)->bool {
        let Some(files)=array(draft,"files") else { return false };
        let mut damaged=false;
        let mut saved=attachments::Attachments::default();
        files.retain(|item|{
            let ok=saved.restore_item(item).is_some();
            damaged|=!ok;
            ok
        });
        damaged
    }
    let Some(desks)=array(j,"desks") else { return true };
    let mut damaged=false;
    desks.retain_mut(|desk|{
        let dir=PathBuf::from(value(desk,"dir"));
        if !dir.is_absolute() { damaged=true; return false }
        let Some(panes)=array(desk,"panes") else { damaged=true; return false };
        for pane in panes {
            let Json::Arr(rows)=pane else { damaged=true; continue };
            let mut numbers=std::collections::HashSet::new();
            for (n,v) in rows.iter_mut().enumerate() {
                let full=v.get("full").bool();
                let num=v.get("number").num().map_or(n as u64+1,|n|(n as u64).max(1));
                let g=v.get("gemini");
                let id=value(v,"id");
                let valid=if !matches!(g,Json::Null) {
                    saved_gemini(g,v.get("review").bool(),full).is_some()
                } else { !v.get("claude").bool() || id.is_empty() || crate::claude::project::Project::reopen(&dir,id,Permission::Read).is_some() };
                if !matches!(v,Json::Obj(_)) || !valid || full && v.get("review").bool() || num.max(v.get("highest").u64())>100_000_000 || !numbers.insert(num) {
                    *v=Json::Null;
                    damaged=true;
                    continue
                }
                if let Json::Obj(m)=v {
                    // 早期记录没写编号，按打开时的顺序补上。
                    if m.get("number").and_then(Json::num).is_none() { m.insert("number".into(),Json::Num(num as f64)); }
                    for name in ["draft","unsent"] {
                        if let Some(d)=m.get_mut(name) { damaged|=clean(d); }
                    }
                }
                if let Some(spare)=array(v,"spare") { for d in spare { damaged|=clean(d); } }
            }
        }
        true
    });
    damaged
}

#[test]
fn gemini_records_preserve_only_matching_access_and_isolate_bad_neighbors() {
    for outer in ["read","review","full"] {
        for inner in ["read","review","full"] {
            let desk=format!(r#"{{"desks":[{{"dir":"C:/test","panes":[[{{"review":{},"full":{},"gemini":{{"transport":"acp","access":"{inner}","turns":[]}}}},{{"draft":{{"text":"草稿"}}}}]]}}]}}"#,
                outer=="review",outer=="full");
            let mut data=Json::parse(&desk).unwrap();
            assert_eq!(isolate(&mut data),outer!=inner,"{outer} / {inner}");
            let rows=data.get("desks").arr()[0].get("panes").arr()[0].arr();
            assert_eq!(rows[0]==Json::Null,outer!=inner);
            assert_eq!(value(rows[1].get("draft"),"text"),"草稿");
        }
    }
}

#[test]
fn bad_image_and_duplicate_number_leave_text_and_neighbors() {
    let mut j=Json::parse(r#"{"desks":[{"dir":"C:/ok","panes":[[{"number":3,"draft":{"text":"hello","files":[[2,"bad","broken",2,1],[1,"keep","ok"]]}},{"number":3},{"number":4}]]}]}"#).unwrap();
    assert!(isolate(&mut j));
    let rows=j.get("desks").arr()[0].get("panes").arr()[0].arr();
    assert_eq!(rows[0].get("draft").get("text").str(),Some("hello"));
    assert_eq!(rows[0].get("draft").get("files").arr().len(),1);
    assert_eq!(rows[1],Json::Null);
    assert_eq!(rows[2].get("number").u64(),4);
}

#[test]
fn one_damaged_record_keeps_the_other_and_the_last_good_backup() {
    let root=crate::config::TempDir(crate::config::temp_path());
    let file=root.0.join("desk.bin");
    let (mut store,_)=Store::load(file.clone()).unwrap();
    let text="{\"format\":2,\"desks\":[\n{\"dir\":\"A\"}\n,\n{\"dir\":\"B\"}\n]}";
    store.save(text).unwrap();
    store.save(text).unwrap();
    let mut bytes=fs::read(&file).unwrap();
    bytes.pop();
    fs::write(&file,&bytes).unwrap();
    let (mut store,j)=Store::load(file.clone()).unwrap();
    let j=j.unwrap();
    assert_eq!(value(&j.get("desks").arr()[0],"dir"),"A");
    assert_eq!(j.get("desks").arr()[1],Json::Null);
    store.save(text).unwrap();
    fs::write(&file,b"bad").unwrap();
    assert_eq!(Store::load(file).unwrap().1,Json::parse(text));
}
