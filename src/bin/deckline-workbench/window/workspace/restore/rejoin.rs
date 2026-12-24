//! 旧版工作台读不懂新版存档时，会把它挪成 desk.damaged，再从空白现场重新开始。
//! 新版打开时把完整的那份接回来，之后新开的会话并进去，两边都不丢。
use super::*;
use std::collections::BTreeSet;

/// 没被占用的文件名。先前留下的原件不覆盖。
pub(super) fn free(file:&Path,ext:&str)->PathBuf {
    (0..).map(|n|file.with_extension(if n==0 { ext.into() } else { format!("{n}.{ext}") })).find(|p|!p.exists()).unwrap()
}

/// 被挪开、现在能完整读出的存档。读不全的留在原处。
pub(super) fn find(file:&Path)->Option<(PathBuf,Json)> {
    let stem=file.file_stem()?.to_str()?;
    fs::read_dir(file.parent()?).ok()?.flatten().map(|e|e.path())
        .filter(|p|p.extension().is_some_and(|e|e=="damaged") && p.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.strip_prefix(stem).is_some_and(|s|s.starts_with('.'))))
        .find_map(|p|{
            let (mut j,partial)=records::decode(&Store::read(&p).ok()??).ok()?;
            if partial { return None }
            records::isolate(&mut j);
            Some((p,j))
        })
}

/// 后台还有任务或派单没收尾时先不接。合并会改会话编号，任务会找不到原来的会话。
pub(super) fn live(now:&Json)->bool {
    Json::parse(value(now,"orders")).is_some_and(|j|!j.arr().is_empty())
        || rows(now).any(|(_,v)|v.get("subscription").get("turn").u64()!=0 || matches!(v.get("waiting"),Json::Obj(_)))
}

fn rows(j:&Json)->impl Iterator<Item=(PathBuf,&Json)> {
    j.get("desks").arr().iter().flat_map(|d|d.get("panes").arr().iter().flat_map(Json::arr).map(move |v|(PathBuf::from(value(d,"dir")),v)))
}

fn list<'a>(j:&'a mut Json,name:&str)->&'a mut Vec<Json> {
    let Json::Obj(m)=j else { unreachable!() };
    let slot=m.entry(name.into()).or_insert(Json::Null);
    if !matches!(slot,Json::Arr(_)) { *slot=Json::Arr(Vec::new()); }
    let Json::Arr(a)=slot else { unreachable!() };
    a
}

fn set(j:&mut Json,name:&str,v:Json) { if let Json::Obj(m)=j { m.insert(name.into(),v); } }

fn listed(e:&Json)->String { identity(Path::new(value(e,"space")),value(e,"agent"),value(e,"id")) }

/// 会话换了编号，协作记录里指向它的编号一起换。
fn renumber(v:&mut Json,map:&BTreeMap<u64,u64>) {
    if let Some(n)=map.get(&v.get("number").u64()) { set(v,"number",Json::Num(*n as f64)); }
    let Json::Obj(m)=v else { return };
    let Some(relay @ Json::Obj(_))=m.get_mut("relay") else { return };
    for job in list(relay,"history").iter_mut().filter(|j|matches!(j,Json::Obj(_))) {
        for a in list(job,"answers") {
            if let Json::Arr(a)=a && let Some(n)=a.get(1).and_then(|n|map.get(&n.u64())) { a[1]=Json::Num(*n as f64); }
        }
    }
}

/// `old` 是接回来的存档，`now` 是之后新开的现场，`index` 是单独落盘的已关闭列表。
/// 同一条会话两边都有时用新的那份，之后关闭或删除的不再带回来。
pub(super) fn join(mut old:Json,now:&Json,index:Option<&Json>)->Json {
    let gone=index.map(|x|x.get("gone").arr().iter().filter_map(Json::str).collect::<BTreeSet<_>>()).unwrap_or_default();
    let closed=index.filter(|x|x.get("stamp").u64()>now.get("catalogStamp").u64()).unwrap_or(now).get("catalog").arr();
    let mut catalog=closed.to_vec();
    let shut=closed.iter().map(|e|(listed(e),e.get("activity").u64())).collect::<BTreeMap<_,_>>();
    let mut fresh=rows(now).filter_map(|(dir,v)|Some((catalog::row_tag(&dir,v)?,v.clone()))).collect::<BTreeMap<_,_>>();
    let open=fresh.keys().cloned().collect::<BTreeSet<_>>();
    catalog.extend(old.get("catalog").arr().iter().filter(|e|{
        let t=listed(e);
        !shut.contains_key(&t) && !open.contains(&t) && !gone.contains(t.as_str())
    }).cloned());

    let desks=list(&mut old,"desks");
    for d in desks.iter_mut() {
        let dir=PathBuf::from(value(d,"dir"));
        for pane in list(d,"panes") {
            let Json::Arr(rows)=pane else { continue };
            rows.retain_mut(|v|{
                let Some(t)=catalog::row_tag(&dir,v) else { return *v!=Json::Null };
                // 列表落盘可能晚于重新打开。关闭以后又聊过的才算真的关了。
                if gone.contains(t.as_str()) || shut.get(&t).is_some_and(|at|*at>v.get("activity").u64()) { return false }
                if let Some(mut newer)=fresh.remove(&t) {
                    for name in ["number","highest","current"] { set(&mut newer,name,v.get(name).clone()); }
                    *v=newer;
                }
                true
            });
        }
    }
    for d in now.get("desks").arr() {
        let dir=PathBuf::from(value(d,"dir"));
        let Some(home)=desks.iter_mut().find(|h|key(Path::new(value(h,"dir")))==key(&dir)) else { desks.push(d.clone()); continue };
        // 两边都有这个项目：只并进有内容的会话，空白标签不要。
        let mut top=home.get("panes").arr().iter().flat_map(Json::arr).map(|v|v.get("number").u64().max(v.get("highest").u64())).max().unwrap_or(0);
        let added=d.get("panes").arr().iter().map(|p|p.arr().iter().filter(|v|catalog::row_tag(&dir,v).map_or_else(||worth(v),|t|fresh.contains_key(&t))).cloned().collect::<Vec<_>>()).collect::<Vec<_>>();
        let map=added.iter().flatten().map(|v|{ top+=1; (v.get("number").u64(),top) }).collect::<BTreeMap<_,_>>();
        for (pane,rows) in list(home,"panes").iter_mut().zip(added) {
            let Json::Arr(pane)=pane else { continue };
            let taken=pane.iter().any(|v|v.get("current").bool());
            for mut v in rows {
                renumber(&mut v,&map);
                if taken { set(&mut v,"current",Json::Bool(false)); }
                pane.push(v);
            }
        }
    }

    let open=rows(&old).filter_map(|(dir,v)|catalog::row_tag(&dir,v)).collect::<BTreeSet<_>>();
    catalog.retain(|e|!open.contains(&listed(e)));

    // 窗口、选中的项目和后台身份沿用现在的，会话和标记用合并后的。
    let mut out=now.clone();
    for name in ["closed","owners","notes"] {
        let mut both=old.get(name).arr().to_vec();
        both.extend(now.get(name).arr().iter().cloned());
        set(&mut out,name,Json::Arr(both));
    }
    for name in ["desks","orders"] { set(&mut out,name,old.get(name).clone()); }
    set(&mut out,"catalog",Json::Arr(catalog));
    set(&mut out,"catalogStamp",Json::Num(index.map_or(0,|x|x.get("stamp").u64()).max(now.get("catalogStamp").u64()) as f64));
    out
}

#[cfg(test)]
fn row(id:&str,number:u64,more:&str)->String { format!(r#"{{"claude":true,"id":"{id}","number":{number},"highest":{number}{more}}}"#) }

#[test]
fn earlier_chats_come_back_and_new_ones_join_without_duplicates() {
    let entry=|id:&str|format!(r#"{{"space":"C:/repo","agent":"Claude","id":"{id}","activity":7,"file":"x"}}"#);
    let relay=r#","relay":{"history":[{"id":"j","answers":[[0,1,"Claude","问"],[1,2,"Codex","答"]]}]}"#;
    let old=Json::parse(&format!(r#"{{"format":2,"host":"old","orders":"[]","catalogStamp":5,"catalog":[{},{},{}],"closed":[["a","旧名",false,false]],
        "desks":[{{"dir":"C:/repo","panes":[[{},{},{},null],[]]}},{{"dir":"C:/other","panes":[[{}],[]]}}]}}"#,
        entry("shut-old"),entry("shut-deleted"),entry("reopened"),
        row("one",1,r#","current":true,"activity":7"#),row("both",2,""),row("closed-later",3,""),row("far",1,""))).unwrap();
    let now=Json::parse(&format!(r#"{{"format":2,"host":"new","selected":"C:/repo","orders":"[]","catalogStamp":9,"catalog":[{}],"closed":[["a","新名",false,false]],
        "desks":[{{"dir":"C:/repo","panes":[[{},{},{}],[{{"number":9,"current":true}}]]}},{{"dir":"C:/new","panes":[[{}],[]]}}]}}"#,
        format!("{},{}",entry("closed-later"),entry("one")),
        row("lead",1,&format!(r#","current":true{relay}"#)),row("mate",2,""),row("both",4,r#","title":"接着聊过""#),row("reopened",1,""))).unwrap();
    let index=Json::parse(&format!(r#"{{"stamp":7,"gone":[{}],"catalog":[]}}"#,quote(&identity(Path::new("C:/repo"),"Claude","shut-deleted")))).unwrap();
    let out=join(old,&now,Some(&index));
    let desks=out.get("desks").arr();
    assert_eq!(desks.iter().map(|d|value(d,"dir")).collect::<Vec<_>>(),["C:/repo","C:/other","C:/new"]);
    let panes=desks[0].get("panes").arr();
    let seen=panes[0].arr().iter().map(|v|(value(v,"id"),v.get("number").u64())).collect::<Vec<_>>();
    assert_eq!(seen,[("one",1),("both",2),("lead",3),("mate",4)],"之后关掉的不再开成标签，重名编号往后排");
    assert!(panes[1].arr().is_empty(),"空白标签不并进来");
    assert_eq!(value(&panes[0].arr()[1],"title"),"接着聊过","两边都有时用新的那份");
    assert_eq!(panes[0].arr().iter().filter(|v|v.get("current").bool()).count(),1);
    let answers=panes[0].arr()[2].get("relay").get("history").arr()[0].get("answers").arr();
    assert_eq!(answers.iter().map(|a|a.arr()[1].u64()).collect::<Vec<_>>(),[3,4],"协作记录跟着换编号");
    let shut=out.get("catalog").arr().iter().map(|e|value(e,"id")).collect::<Vec<_>>();
    assert_eq!(shut,["closed-later","shut-old","reopened"],"删掉的不带回来");
    assert_eq!((value(&out,"host"),value(&out,"selected"),out.get("catalogStamp").u64()),("new","C:/repo",9));
    assert_eq!(out.get("closed").arr().last().unwrap().arr()[1].str(),Some("新名"));
}

#[test]
fn running_tasks_postpone_the_join() {
    let now=|orders:&str,more:&str|Json::parse(&format!(r#"{{"orders":{},"desks":[{{"dir":"C:/repo","panes":[[{}],[]]}}]}}"#,quote(orders),row("a",1,more))).unwrap();
    assert!(!live(&now("[\n\n]","")));
    assert!(live(&now("[\n{}\n]","")));
    assert!(live(&now("[]",r#","subscription":{"turn":3}"#)));
    assert!(live(&now("[]",r#","waiting":{"group":1}"#)));
}

#[test]
fn only_a_complete_set_aside_file_is_joined_once_and_originals_are_never_overwritten() {
    let root=crate::config::TempDir(crate::config::temp_path());
    let file=root.0.join("desk.bin");
    let text=|id:&str|format!("{{\"format\":2,\"desks\":[{{\"dir\":\"C:/repo\",\"panes\":[[\n{{\"id\":\"{id}\"}}\n,\n{{\"id\":\"{id}-2\"}}\n],[]]}}]}}");
    let (mut store,_)=Store::load(file.clone()).unwrap();
    store.save(&text("old")).unwrap();
    assert!(find(&file).is_none());
    // 旧版读不懂，挪开后另起一份。
    let set_aside=file.with_extension("damaged");
    fs::rename(&file,&set_aside).unwrap();
    let (mut store,_)=Store::load(file.clone()).unwrap();
    store.save(&text("new")).unwrap();
    let (kept,j)=find(&file).unwrap();
    assert_eq!((kept==set_aside,j.get("desks").arr().len()),(true,1));
    store.rejoined=Some(kept);
    store.save(&text("both")).unwrap();
    assert!(find(&file).is_none() && !set_aside.exists() && file.with_extension("rejoined").exists());
    // 真的读不全的留在原处，不接，也不会被下一份覆盖。
    let mut bytes=fs::read(&file).unwrap();
    bytes.pop();
    fs::write(&set_aside,&bytes).unwrap();
    assert!(find(&file).is_none());
    let (mut store,_)=Store::load(file.clone()).unwrap();
    store.aside=Some("damaged");
    store.save(&text("again")).unwrap();
    assert_eq!(fs::read(&set_aside).unwrap(),bytes);
    assert!(find(&file).unwrap().0.ends_with("desk.1.damaged"));
}

/// 用一份真实存档的副本核对接回结果。DECKLINE_SCENE 指向放着 desk.bin 和 desk.damaged 的目录，只读。
#[test]
#[ignore]
fn live_scene_keeps_every_chat() {
    let file=PathBuf::from(std::env::var_os("DECKLINE_SCENE").unwrap()).join("desk.bin");
    let whole=records::decode(&fs::read(file.with_extension("damaged")).unwrap()).unwrap().0;
    let now=Store::load(file.clone()).unwrap().1.unwrap();
    let (_,old)=find(&file).unwrap();
    let count=|j:&Json|rows(j).filter(|(d,v)|catalog::row_tag(d,v).is_some()).count();
    let tags=|j:&Json|rows(j).filter_map(|(d,v)|catalog::row_tag(&d,v)).collect::<BTreeSet<_>>();
    println!("原存档 {} 条，能读 {} 条，之后新开 {} 条，后台在忙 {}",count(&whole),count(&old),count(&now),live(&now));
    for t in tags(&whole).difference(&tags(&old)) { println!("读不出 {t}"); }
    let out=join(old.clone(),&now,None);
    println!("合并后 {} 条，已关闭 {} 条",count(&out),out.get("catalog").arr().len());
    let all=tags(&out);
    let shut=out.get("catalog").arr().iter().map(listed).collect::<BTreeSet<_>>();
    assert!(tags(&old).is_subset(&all) && tags(&now).is_subset(&all) && all.is_disjoint(&shut));
    for d in out.get("desks").arr() { for p in d.get("panes").arr() {
        let n=p.arr().iter().map(|v|v.get("number").u64()).collect::<Vec<_>>();
        assert_eq!(n.iter().collect::<BTreeSet<_>>().len(),n.len(),"{} {n:?}",value(d,"dir"));
    }}
}
