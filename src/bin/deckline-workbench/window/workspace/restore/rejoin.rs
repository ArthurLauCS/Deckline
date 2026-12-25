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

/// 会话原来和现在的位置：第几栏、多少号。
type Moves=BTreeMap<(u64,u64),(u64,u64)>;

/// 会话换了编号或换了栏，协作记录里指向它的一起换。记下以后标签挪过栏的，编号只对得上一条就是它。
fn redirect(v:&mut Json,moves:&Moves) {
    let find=|side:u64,n:u64|moves.get(&(side,n)).or_else(||{ let mut same=moves.iter().filter(|m|m.0.1==n); let one=same.next()?; same.next().is_none().then_some(one.1) }).copied();
    let Json::Obj(m)=v else { return };
    let Some(relay @ Json::Obj(_))=m.get_mut("relay") else { return };
    for job in list(relay,"history").iter_mut().filter(|j|matches!(j,Json::Obj(_))) {
        for a in list(job,"answers") {
            if let Json::Arr(a)=a && let [side,n,..]=&a[..] && let Some((side,n))=find(side.u64(),n.u64()) { a[0]=Json::Num(side as f64); a[1]=Json::Num(n as f64); }
        }
    }
}

/// 两边都有的会话，旧存档里没发出去的内容不丢：输入框空着就放回去，也写了别的就收进暂存。
fn keep_drafts(v:&mut Json,past:&Json) {
    let empty=|d:&Json|value(d,"text").is_empty() && d.get("files").arr().is_empty();
    let mut spare=past.get("spare").arr().to_vec();
    let draft=past.get("draft");
    if !empty(draft) {
        if empty(v.get("draft")) { for name in ["draft","start","end","origin","excerpt"] { set(v,name,past.get(name).clone()); } }
        else if draft!=v.get("draft") { spare.push(draft.clone()); }
    }
    if !empty(past.get("unsent")) { spare.push(past.get("unsent").clone()); }
    // CLI 里也写了别的，先前那句收进暂存，不拼成一条命令。
    let line=value(past,"cliDraft");
    if value(v,"cliDraft").trim().is_empty() { set(v,"cliDraft",past.get("cliDraft").clone()); }
    else if !line.trim().is_empty() && line!=value(v,"cliDraft") { spare.push(words(line)); }
    if !spare.is_empty() { let now=list(v,"spare"); for d in spare { if !now.contains(&d) { now.push(d); } } }
    let (before,after)=(value(past,"btw"),value(v,"btw"));
    if before!=after { let all=crate::window::chat::join_btw(before,after); set(v,"btw",Json::Str(all)); }
}

/// 只有文字的一份草稿。
fn words(s:&str)->Json { Json::Obj([("text".into(),Json::Str(s.into())),("files".into(),Json::Arr(Vec::new()))].into()) }

/// 会话后来已经收进列表，它没发出去的字另放一条空白会话，权限和分工照旧，编号由调用方另给。没有这些字就不留。
fn leftover(v:&Json)->Option<Json> {
    let mut left=Json::Obj(["claude","review","full","highest","draft","start","end","unsent","spare","btw","team","activity"].map(|name|(name.to_owned(),v.get(name).clone())).into());
    // 没发的命令是写给那条会话的，收进暂存，不替用户放进新的 CLI。
    let line=value(v,"cliDraft");
    if !line.trim().is_empty() { list(&mut left,"spare").push(words(line)); }
    if !worth(&left) { return None }
    if matches!(v.get("gemini"),Json::Obj(_)) {
        let access=if v.get("full").bool() { "full" } else if v.get("review").bool() { "review" } else { "read" };
        set(&mut left,"gemini",Json::Obj([("transport",Json::Str("acp".into())),("access",Json::Str(access.into())),("turns",Json::Arr(Vec::new()))].map(|(k,j)|(k.to_owned(),j)).into()));
    }
    set(&mut left,"explicit",Json::Bool(true));
    Some(left)
}

/// 两边都有的会话，以前派过的活也留着，排在后来的前面。
fn recall(v:&mut Json,past:&Json) {
    let past=past.get("history").arr();
    if past.is_empty() { return }
    if !matches!(v.get("relay"),Json::Obj(_)) { set(v,"relay",Json::Obj(Default::default())); }
    let Json::Obj(m)=v else { return };
    let history=list(m.get_mut("relay").unwrap(),"history");
    let later=history.iter().map(|j|value(j,"id").to_owned()).collect::<BTreeSet<_>>();
    let mut all=past.iter().filter(|j|!later.contains(value(j,"id"))).cloned().collect::<Vec<_>>();
    all.append(history);
    *history=all;
}

/// `old` 是接回来的存档，`now` 是之后新开的现场，`index` 是单独落盘的已关闭列表。
/// 同一条会话两边都有时用新的那份，之后关闭或删除的不再带回来。停在哪一条、哪一栏也照新的来。
pub(super) fn join(mut old:Json,now:&Json,index:Option<&Json>)->Json {
    let gone=index.map(|x|x.get("gone").arr().iter().filter_map(Json::str).collect::<BTreeSet<_>>()).unwrap_or_default();
    // 关闭、删除和重开先写进单独的列表。它比现场新，就先照它把现场理一遍。
    let newer=index.filter(|x|x.get("stamp").u64()>now.get("catalogStamp").u64());
    let mut catalog=newer.unwrap_or(now).get("catalog").arr().to_vec();
    let shut=catalog.iter().map(|e|(listed(e),e.get("activity").u64())).collect::<BTreeMap<_,_>>();
    // 后来的现场里还开着、更晚的列表却收着的，是看了一眼又关掉的，没聊过，活动时刻不会变。
    let closed=newer.map(|_|rows(now).filter_map(|(dir,v)|catalog::row_tag(&dir,v)).filter(|t|shut.contains_key(t)).collect::<BTreeSet<_>>()).unwrap_or_default();
    let now=&if newer.is_some() { without(now,|dir,v|catalog::row_tag(dir,v).is_some_and(|t|gone.contains(t.as_str()) || shut.contains_key(&t))) } else { now.clone() };
    // 重开了还没存进现场的，和原来就关着的，都接在后面。同一条留最前面那份。
    for e in newer.into_iter().flat_map(|x|x.get("open").arr()).chain(old.get("catalog").arr()) { if !gone.contains(listed(e).as_str()) { catalog.push(e.clone()); } }

    let mut fresh=rows(now).filter_map(|(dir,v)|Some((catalog::row_tag(&dir,v)?,v.clone()))).collect::<BTreeMap<_,_>>();
    let mut reopened=newer.into_iter().flat_map(|x|x.get("open").arr()).filter_map(|e|Some((listed(e),catalog::body(e)?))).collect::<BTreeMap<_,_>>();
    let mut records=BTreeMap::new();
    let desks=list(&mut old,"desks");
    for d in desks.iter_mut() {
        let dir=PathBuf::from(value(d,"dir"));
        for pane in list(d,"panes") {
            let Json::Arr(rows)=pane else { continue };
            let mut top=rows.iter().map(|v|v.get("number").u64().max(v.get("highest").u64())).max().unwrap_or(0);
            rows.retain_mut(|v|{
                let Some(t)=catalog::row_tag(&dir,v) else { return *v!=Json::Null };
                if gone.contains(t.as_str()) { return false }
                let at=v.get("activity").u64();
                // 列表落盘可能晚于重新打开。关闭以后又聊过的才算真的关了。
                if shut.get(&t).is_some_and(|&then|then>at || then==at && closed.contains(&t)) {
                    let Some(left)=leftover(v) else { return false };
                    // 换个编号，以前的回执指的还是关掉的那条。
                    top+=1;
                    *v=left;
                    set(v,"number",Json::Num(top as f64));
                    return true
                }
                // 重开了还没存进现场的，关闭时写下的那份聊得更多就用它，聊得一样多只补没发的字。
                let body=reopened.remove(&t).map(|b|(b.get("activity").u64(),b)).filter(|b|b.0>=at);
                if let Some((_,b))=body.as_ref().filter(|b|b.0==at && !fresh.contains_key(&t)) { keep_drafts(v,b); }
                if let Some(mut newer)=fresh.remove(&t).or_else(||body.filter(|b|b.0>at).map(|b|b.1)) {
                    for name in ["number","highest","current"] { set(&mut newer,name,v.get(name).clone()); }
                    let past=std::mem::replace(v,newer);
                    keep_drafts(v,&past);
                    records.insert(t,past.get("relay").clone());
                }
                true
            });
        }
    }
    for d in now.get("desks").arr() {
        let dir=PathBuf::from(value(d,"dir"));
        let Some(home)=desks.iter_mut().find(|h|key(Path::new(value(h,"dir")))==key(&dir)) else { desks.push(d.clone()); continue };
        // 工作树是哪个仓库的，旧存档没记就用新的。
        if home.get("home").str().is_none() && d.get("home").str().is_some() { set(home,"home",d.get("home").clone()); }
        // 两边都有这个项目：只并进有内容的会话，空白标签不要。
        let mut top=home.get("panes").arr().iter().flat_map(Json::arr).map(|v|v.get("number").u64().max(v.get("highest").u64())).max().unwrap_or(0);
        let added=d.get("panes").arr().iter().map(|p|p.arr().iter().filter(|v|catalog::row_tag(&dir,v).map_or_else(||worth(v),|t|fresh.contains_key(&t))).cloned().collect::<Vec<_>>()).collect::<Vec<_>>();
        let mut moves=Moves::new();
        let mut seats=BTreeMap::new();
        // 两边都有的那几条留在原来的位置，协作记录里指到它们的也照原来的位置写。
        for (i,v) in d.get("panes").arr().iter().enumerate().flat_map(|(i,p)|p.arr().iter().map(move |v|(i as u64,v))) {
            let Some(t)=catalog::row_tag(&dir,v).filter(|t|records.contains_key(t)) else { continue };
            let Some(at)=home.get("panes").arr().iter().enumerate().find_map(|(side,p)|Some((side as u64,p.arr().iter().find(|v|catalog::row_tag(&dir,v).as_ref()==Some(&t))?.get("number").u64()))) else { continue };
            moves.insert((i,v.get("number").u64()),at);
            // 它后来带的队友坐到它对面，不和它挤在一栏。
            for a in v.get("relay").get("history").arr().iter().flat_map(|j|j.get("answers").arr()) { if let [side,n,..]=a.arr() { seats.insert((side.u64(),n.u64()),1-at.0.min(1)); } }
        }
        let mut placed=[Vec::new(),Vec::new()];
        for (i,v) in added.into_iter().enumerate().flat_map(|(i,p)|p.into_iter().map(move |v|(i,v))) {
            let from=(i as u64,v.get("number").u64());
            let side=seats.get(&from).copied().unwrap_or(from.0);
            top+=1;
            moves.insert(from,(side,top));
            placed[side.min(1) as usize].push((from,v));
        }
        for v in list(home,"panes").iter_mut().filter_map(|p|if let Json::Arr(rows)=p { Some(rows) } else { None }).flatten() {
            let Some(past)=catalog::row_tag(&dir,v).and_then(|t|records.get(&t)) else { continue };
            redirect(v,&moves);
            recall(v,past);
        }
        // 每栏在前面的是哪一条、主对话在哪一栏，都照之后用过的来，之后没用过的还是原来那样。空白标签不算用过。
        let used=d.get("panes").arr().iter().map(|p|p.arr().iter().find(|v|v.get("current").bool()).map(|v|(catalog::row_tag(&dir,v),worth(v))).filter(|(t,w)|t.is_some() || *w).map(|v|v.0)).collect::<Vec<_>>();
        let last=d.get("side").num().map(|n|n as usize);
        let order=last.into_iter().chain((0..used.len()).filter(|&i|Some(i)!=last)).collect::<Vec<_>>();
        let mut lead=None;
        for (i,(pane,rows)) in list(home,"panes").iter_mut().zip(placed).enumerate() {
            let Json::Arr(pane)=pane else { continue };
            let earlier=pane.len();
            for (from,mut v) in rows {
                if let Some(at)=moves.get(&from) { set(&mut v,"number",Json::Num(at.1 as f64)); }
                redirect(&mut v,&moves);
                pane.push(v);
            }
            let find=|from:usize|match used.get(from)? {
                Some(Some(tag))=>pane.iter().position(|v|catalog::row_tag(&dir,v).as_ref()==Some(tag)),
                // 还没有编号的只会留在原来那一栏。
                Some(None) if from==i=>pane.iter().skip(earlier).position(|v|v.get("current").bool()).map(|n|n+earlier),
                _=>None,
            };
            let front=order.iter().find_map(|&from|Some((from,find(from)?)));
            if front.is_some_and(|(from,_)|Some(from)==last) { lead=Some(i); }
            if let Some(at)=front.map(|v|v.1).or_else(||pane.iter().position(|v|v.get("current").bool())) {
                for (n,v) in pane.iter_mut().enumerate() { set(v,"current",Json::Bool(n==at)); }
            }
        }
        if let Some(i)=lead { set(home,"side",Json::Num(i as f64)); }
    }

    let mut known=rows(&old).filter_map(|(dir,v)|catalog::row_tag(&dir,v)).collect::<BTreeSet<_>>();
    catalog.retain(|e|known.insert(listed(e)));

    // 窗口、选中的项目和后台身份沿用现在的，会话和标记用合并后的。启动时看哪一栏，跟着选中的项目走。
    let mut out=now.clone();
    if let Some(side)=old.get("desks").arr().iter().find(|d|key(Path::new(value(d,"dir")))==key(Path::new(value(now,"selected")))).map(|d|d.get("side")).filter(|s|s.num().is_some()) { set(&mut out,"focus",side.clone()); }
    // 删掉的会话，改过的名字和轮次标记也不带回来。
    let marks=gone.iter().flat_map(|t|[Some((*t).to_owned()),catalog::note_tag(t)]).flatten().collect::<BTreeSet<_>>();
    for name in ["closed","owners","notes"] {
        let mut both=old.get(name).arr().to_vec();
        both.extend(now.get(name).arr().iter().cloned());
        if name!="owners" { both.retain(|v|!v.arr().first().and_then(Json::str).is_some_and(|t|marks.contains(t))); }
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
        "desks":[{{"dir":"C:/repo","side":1,"panes":[[{},{},{},null],[]]}},{{"dir":"C:/other","side":1,"panes":[[{}],[]]}}]}}"#,
        entry("shut-old"),entry("shut-deleted"),entry("reopened"),
        row("one",1,r#","current":true,"activity":7"#),row("both",2,""),row("closed-later",3,""),row("far",1,""))).unwrap();
    let now=Json::parse(&format!(r#"{{"format":2,"host":"new","selected":"C:/repo","orders":"[]","catalogStamp":9,"catalog":[{}],"closed":[["a","新名",false,false]],
        "desks":[{{"dir":"C:/repo","side":0,"panes":[[{},{},{}],[{{"number":9,"current":true}}]]}},{{"dir":"C:/new","panes":[[{}],[]]}}]}}"#,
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
    let front=panes[0].arr().iter().filter(|v|v.get("current").bool()).map(|v|value(v,"id")).collect::<Vec<_>>();
    assert_eq!((front,desks[0].get("side").u64(),desks[1].get("side").u64()),(vec!["lead"],0,1),"停在刚用过的那条，没再打开过的项目照旧");
    let answers=panes[0].arr()[2].get("relay").get("history").arr()[0].get("answers").arr();
    assert_eq!(answers.iter().map(|a|a.arr()[1].u64()).collect::<Vec<_>>(),[3,4],"协作记录跟着换编号");
    let shut=out.get("catalog").arr().iter().map(|e|value(e,"id")).collect::<Vec<_>>();
    assert_eq!(shut,["closed-later","shut-old","reopened"],"删掉的不带回来");
    assert_eq!((value(&out,"host"),value(&out,"selected"),out.get("catalogStamp").u64()),("new","C:/repo",9));
    assert_eq!(out.get("closed").arr().last().unwrap().arr()[1].str(),Some("新名"));
}

// 之后只开了旧版看一眼、没聊过，或者聊的那条在旧存档里排在另一栏，都不能停错地方。
#[test]
fn the_chat_used_last_stays_in_front_after_the_join() {
    let scene=|side:usize,left:&str,right:&str|Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","side":{side},"panes":[[{left}],[{right}]]}}]}}"#)).unwrap();
    let on=r#","current":true"#;
    let front=|j:&Json|{
        let d=&j.get("desks").arr()[0];
        (d.get("side").u64(),d.get("panes").arr().iter().map(|p|p.arr().iter().filter(|v|v.get("current").bool()).map(|v|value(v,"id").to_owned()).collect::<Vec<_>>().join("+")).collect::<Vec<_>>())
    };
    let old=||scene(1,&format!("{},{}",row("a",1,""),row("b",2,on)),&row("c",3,on));
    let blank=r#"{"number":1,"current":true}"#;
    assert_eq!(front(&join(old(),&scene(0,blank,blank),None)),(1,vec!["b".into(),"c".into()]),"只看了一眼");
    assert_eq!(front(&join(old(),&scene(0,&row("a",1,on),""),None)),(0,vec!["a".into(),"c".into()]),"接着聊了原来的另一条");
    assert_eq!(front(&join(old(),&scene(1,"",&row("a",1,on)),None)),(0,vec!["a".into(),"c".into()]),"那条在旧存档里排在另一栏");
    assert_eq!(front(&join(old(),&scene(1,"",&format!("{},{}",row("a",1,""),row("d",2,on))),None)),(1,vec!["b".into(),"d".into()]),"新开了一条");
}

// 关闭、删除和重开先写进单独的列表。它比现场新的时候，新现场也要照它来。
#[test]
fn a_newer_list_settles_what_was_closed_deleted_or_reopened() {
    let entry=|id:&str,activity:u64|format!(r#"{{"space":"C:/repo","agent":"Claude","id":"{id}","activity":{activity},"file":"x"}}"#);
    let scene=|stamp:u64,catalog:&str,left:&str|Json::parse(&format!(r#"{{"orders":"[]","catalogStamp":{stamp},"catalog":[{catalog}],"desks":[{{"dir":"C:/repo","side":0,"panes":[[{left}],[]]}}]}}"#)).unwrap();
    let old=scene(2,&entry("again",1),&row("one",1,r#","current":true"#));
    let now=scene(5,"",&[row("closed",1,""),row("deleted",2,""),row("kept",3,r#","current":true"#)].join(","));
    let index=Json::parse(&format!(r#"{{"stamp":9,"gone":[{}],"catalog":[{}],"open":[{},{}]}}"#,quote(&identity(Path::new("C:/repo"),"Claude","deleted")),entry("closed",9),entry("again",8),entry("kept",8))).unwrap();
    let out=join(old,&now,Some(&index));
    assert_eq!(out.get("desks").arr()[0].get("panes").arr()[0].arr().iter().map(|v|value(v,"id")).collect::<Vec<_>>(),["one","kept"],"关掉和删掉的不再开成标签");
    assert_eq!(out.get("catalog").arr().iter().map(|e|(value(e,"id"),e.get("activity").u64())).collect::<Vec<_>>(),[("closed",9),("again",8)],"重开过、还没存进现场的放回列表");
    assert_eq!(out.get("catalogStamp").u64(),9);
}

// 队长两边都有、队友是后来新开的：队友换了编号，队长记着的回执也要换。以前派过的活还在。
#[test]
fn team_records_of_a_shared_lead_follow_the_new_numbers() {
    let job=|id:&str,n:u64|format!(r#"{{"id":"{id}","answers":[[1,{n},"Codex","答"]]}}"#);
    let lead=|jobs:&str|row("lead",1,&format!(r#","current":true,"relay":{{"history":[{jobs}]}}"#));
    let scene=|left:&str,right:&str|Json::parse(&format!(r#"{{"orders":"[]","selected":"C:/repo","focus":1,"desks":[{{"dir":"C:/repo","side":0,"panes":[[{left}],[{right}]]}}]}}"#)).unwrap();
    let out=join(scene(&lead(&job("before",2)),&row("mate",2,"")),&scene(&lead(&job("after",2)),&row("newcomer",2,"")),None);
    let panes=out.get("desks").arr()[0].get("panes").arr();
    assert_eq!(panes[1].arr().iter().map(|v|(value(v,"id"),v.get("number").u64())).collect::<Vec<_>>(),[("mate",2),("newcomer",3)]);
    let history=panes[0].arr()[0].get("relay").get("history").arr();
    assert_eq!(history.iter().map(|j|(value(j,"id"),j.get("answers").arr()[0].arr()[1].u64())).collect::<Vec<_>>(),[("before",2),("after",3)]);
    assert_eq!(out.get("focus").u64(),0,"启动时看的那一栏跟着用过的那条走");
}

// 早期存档的会话没有编号，按排列顺序补上，合并以后也不重复。
#[test]
fn chats_saved_without_numbers_keep_their_order_and_never_share_one() {
    let bare=|id:&str|format!(r#"{{"claude":false,"id":"{id}"}}"#);
    let mut now=Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","panes":[[{},{}],[{}]]}}]}}"#,bare("a"),bare("b"),bare("c"))).unwrap();
    assert!(!records::isolate(&mut now));
    let old=Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","panes":[[{}],[]]}}]}}"#,row("one",1,""))).unwrap();
    let out=join(old,&now,None);
    let mut numbers=out.get("desks").arr()[0].get("panes").arr().iter().flat_map(Json::arr).map(|v|v.get("number").u64()).collect::<Vec<_>>();
    numbers.sort_unstable();
    assert_eq!(numbers,[1,2,3,4]);
}

// 两边都有的会话，旧存档里没发的内容不能被后来的空白盖掉。
#[test]
fn unsent_text_in_the_earlier_save_survives_the_join() {
    let scene=|rows:&str|Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","side":0,"panes":[[{rows}],[]]}}]}}"#)).unwrap();
    let draft=|text:&str|format!(r#"{{"text":"{text}","files":[]}}"#);
    let old=scene(&[row("empty",1,&format!(r#","draft":{},"start":2,"end":2,"btw":"顺便","cliDraft":"命令""#,draft("没发的"))),row("both",2,&format!(r#","draft":{},"spare":[{}]"#,draft("旧草稿"),draft("暂存"))),
        row("same",3,&format!(r#","draft":{}"#,draft("一样")))].join(","));
    let now=scene(&[row("empty",1,&format!(r#","draft":{}"#,draft(""))),row("both",2,&format!(r#","draft":{},"btw":"新的""#,draft("新草稿"))),row("same",3,&format!(r#","draft":{}"#,draft("一样")))].join(","));
    let out=join(old,&now,None);
    let rows=out.get("desks").arr()[0].get("panes").arr()[0].arr();
    let text=|v:&Json|value(v.get("draft"),"text").to_owned();
    let spare=|v:&Json|v.get("spare").arr().iter().map(|d|value(d,"text").to_owned()).collect::<Vec<_>>();
    assert_eq!((text(&rows[0]),rows[0].get("start").u64(),value(&rows[0],"btw"),value(&rows[0],"cliDraft"),spare(&rows[0]).len()),("没发的".into(),2,"顺便","命令",0));
    assert_eq!((text(&rows[1]),spare(&rows[1])),("新草稿".into(),vec!["暂存".into(),"旧草稿".into()]),"两边都写了，旧的收进暂存");
    assert_eq!((text(&rows[2]),spare(&rows[2]).len()),("一样".into(),0));
}

// 「顺便问」和 CLI 里两边都有没发的字：顺便问接在一起，CLI 里原来那句收进暂存，不会拼成一条命令。
#[test]
fn both_side_questions_and_both_cli_lines_survive_the_join() {
    let scene=|more:&str|Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","side":0,"panes":[[{}],[]]}}]}}"#,row("a",1,more))).unwrap();
    let out=join(scene(r#","btw":"先前想问的","cliDraft":"先前的命令""#),&scene(r#","btw":"后来想问的","cliDraft":"后来的命令""#),None);
    let v=&out.get("desks").arr()[0].get("panes").arr()[0].arr()[0];
    assert_eq!((value(v,"btw"),value(v,"cliDraft")),("先前想问的\n\n后来想问的","后来的命令"));
    assert_eq!(v.get("spare").arr().iter().map(|d|value(d,"text")).collect::<Vec<_>>(),["先前的命令"]);
    let same=join(scene(r#","btw":"一样","cliDraft":"一样""#),&scene(r#","btw":"一样","cliDraft":"一样""#),None);
    let v=&same.get("desks").arr()[0].get("panes").arr()[0].arr()[0];
    assert_eq!((value(v,"btw"),v.get("spare").arr().len()),("一样",0),"两边一样的不重复");
}

// 会话后来又聊过、已经收进列表：标签不带回来，原来没发的字另放一条空白会话。删掉的会话连草稿一起不要。
#[test]
fn unsent_text_of_a_chat_closed_later_moves_to_a_blank_one() {
    let entry=|id:&str,activity:u64|format!(r#"{{"space":"C:/repo","agent":"Claude","id":"{id}","activity":{activity}}}"#);
    let old=|more:&str|Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","side":0,"panes":[[{}],[]]}}]}}"#,row("closed",1,&format!(r#","activity":5,"full":true,"title":"旧标题"{more}"#)))).unwrap();
    let now=Json::parse(&format!(r#"{{"orders":"[]","catalogStamp":9,"catalog":[{}],"desks":[{{"dir":"C:/repo","side":0,"panes":[[],[]]}}]}}"#,entry("closed",8))).unwrap();
    let rows=|j:&Json|j.get("desks").arr()[0].get("panes").arr()[0].arr().to_vec();
    let out=join(old(r#","draft":{"text":"没发的","files":[]},"start":1,"end":1,"cliDraft":"没发的命令""#),&now,None);
    let left=rows(&out);
    assert_eq!((left.len(),value(&left[0],"id"),value(left[0].get("draft"),"text"),value(left[0].get("spare").arr().first().unwrap(),"text"),left[0].get("full").bool()),(1,"","没发的","没发的命令",true));
    assert_eq!(left[0].get("number").u64(),2,"不沿用关掉那条的编号");
    assert_eq!(out.get("catalog").arr().len(),1,"会话还在列表里");
    assert!(rows(&join(old(""),&now,None)).is_empty(),"没有草稿的不留空白标签");
    let gone=Json::parse(&format!(r#"{{"stamp":9,"gone":[{}],"catalog":[]}}"#,quote(&identity(Path::new("C:/repo"),"Claude","closed")))).unwrap();
    let kept=Json::parse(r#"{"orders":"[]","catalogStamp":9,"desks":[{"dir":"C:/repo","side":0,"panes":[[],[]]}]}"#).unwrap();
    assert!(rows(&join(old(r#","draft":{"text":"没发的","files":[]}"#),&kept,Some(&gone))).is_empty());
    // Gemini 的权限记在自己的存档里，空白的那条也要装得回来。
    let blank=leftover(&Json::parse(r#"{"number":3,"review":true,"gemini":{"transport":"acp","access":"review","id":"x","tree":"y","scope":"z","turns":[["问","答"]]},"draft":{"text":"没发的","files":[]}}"#).unwrap()).unwrap();
    assert!(saved_gemini(blank.get("gemini"),true,false).is_some_and(|g|g.id().is_empty()) && value(blank.get("draft"),"text")=="没发的");
}

// 重开以后只看了一眼就关掉：活动时刻没变，也不再开成标签。以前没发的字照样留着。
#[test]
fn a_chat_closed_again_without_talking_stays_closed() {
    let scene=|stamp:u64,catalog:&str,left:&str|Json::parse(&format!(r#"{{"orders":"[]","catalogStamp":{stamp},"catalog":[{catalog}],"desks":[{{"dir":"C:/repo","side":0,"panes":[[{left}],[]]}}]}}"#)).unwrap();
    let shown=|j:&Json|j.get("desks").arr()[0].get("panes").arr()[0].arr().iter().map(|v|(value(v,"id").to_owned(),value(v.get("draft"),"text").to_owned())).collect::<Vec<_>>();
    let entry=r#"{"space":"C:/repo","agent":"Claude","id":"a","activity":100}"#;
    let index=Json::parse(&format!(r#"{{"stamp":9,"gone":[],"catalog":[{entry}],"open":[]}}"#)).unwrap();
    let old=|more:&str|scene(1,"",&row("a",1,&format!(r#","activity":100{more}"#)));
    let now=scene(5,"",&row("a",1,r#","activity":100,"current":true"#));
    let out=join(old(""),&now,Some(&index));
    assert!(shown(&out).is_empty());
    assert_eq!(out.get("catalog").arr().len(),1);
    assert_eq!(shown(&join(old(r#","draft":{"text":"没发的","files":[]}"#),&now,Some(&index))),[(String::new(),"没发的".into())]);
    // 列表里收着，后来的现场从没开过它：可能是旧列表没跟上，照旧开着。
    assert_eq!(shown(&join(old(""),&scene(5,entry,""),None)),[("a".into(),String::new())]);
}

// 关掉又马上重开、还没存进现场就退出：关闭时写下的草稿还在。
#[test]
fn a_draft_written_at_the_last_close_survives_a_quick_reopen() {
    let scene=|stamp:u64,left:&str|Json::parse(&format!(r#"{{"orders":"[]","catalogStamp":{stamp},"catalog":[],"desks":[{{"dir":"C:/repo","side":0,"panes":[[{left}],[]]}}]}}"#)).unwrap();
    let texts=|activity:u64,draft:&str|{
        let body=row("a",7,&format!(r#","activity":{activity},"title":"关闭时","draft":{{"text":"{draft}","files":[]}}"#));
        let index=Json::parse(&format!(r#"{{"stamp":9,"gone":[],"catalog":[],"open":[{{"space":"C:/repo","agent":"Claude","id":"a","activity":{activity},"row":{}}}]}}"#,quote(&body))).unwrap();
        let old=scene(1,&row("a",1,r#","activity":100,"title":"旧存档","draft":{"text":"先前的","files":[]}"#));
        let out=join(old,&scene(5,""),Some(&index));
        let rows=out.get("desks").arr()[0].get("panes").arr()[0].arr().to_vec();
        assert_eq!((rows.len(),rows[0].get("number").u64(),out.get("catalog").arr().len()),(1,1,0));
        (value(&rows[0],"title").to_owned(),value(rows[0].get("draft"),"text").to_owned(),rows[0].get("spare").arr().iter().map(|d|value(d,"text").to_owned()).collect::<Vec<_>>())
    };
    assert_eq!(texts(200,"后来的"),("关闭时".into(),"后来的".into(),vec!["先前的".into()]));
    assert_eq!(texts(100,"后来的"),("旧存档".into(),"先前的".into(),vec!["后来的".into()]),"聊得一样多，两份字都留着");
    assert_eq!(texts(50,"发过的"),("旧存档".into(),"先前的".into(),vec![]),"旧存档里又聊过，更早的那份不作数");
}

// 两份存档里主对话在不同的栏：它后来带的队友坐到它对面，回执也跟着指过去。
#[test]
fn teammates_hired_later_sit_opposite_their_lead() {
    let job=|side:u64,n:u64|format!(r#"{{"id":"j{side}{n}","answers":[[{side},{n},"Codex","答"]]}}"#);
    let lead=|more:&str|row("lead",1,&format!(r#","current":true,"relay":{{"history":[{more}]}}"#));
    let scene=|left:&str,right:&str,side:u64|Json::parse(&format!(r#"{{"orders":"[]","desks":[{{"dir":"C:/repo","side":{side},"panes":[[{left}],[{right}]]}}]}}"#)).unwrap();
    let old=scene(&lead(&job(1,2)),&row("early",2,""),0);
    let now=scene(&[row("later",2,r#","current":true"#),row("mine",3,"")].join(","),&lead(&job(0,2)),1);
    let out=join(old,&now,None);
    let d=&out.get("desks").arr()[0];
    let seen=d.get("panes").arr().iter().map(|p|p.arr().iter().map(|v|(value(v,"id").to_owned(),v.get("number").u64())).collect::<Vec<_>>()).collect::<Vec<_>>();
    assert_eq!(seen,[vec![("lead".to_owned(),1),("mine".into(),4)],vec![("early".into(),2),("later".into(),3)]]);
    let answers=d.get("panes").arr()[0].arr()[0].get("relay").get("history").arr().iter().map(|j|{ let a=j.get("answers").arr()[0].arr(); (a[0].u64(),a[1].u64()) }).collect::<Vec<_>>();
    assert_eq!(answers,[(1,2),(1,3)]);
    assert_eq!(d.get("side").u64(),0,"停在主对话");
}

// 删掉的会话，改过的名字和轮次标记也不带回来。工作树属于哪个仓库，旧存档没记的用新的。
#[test]
fn marks_of_deleted_chats_stay_gone_and_worktrees_keep_their_repository() {
    let tag=identity(Path::new("C:/repo"),"Claude","deleted");
    let marks=|tag:&str,id:&str|format!(r#"[[{},"名字",false,false]],"notes":[[{},[[1,2,"标记",""]]]]"#,quote(tag),quote(&session_tag("Claude",id)));
    let old=Json::parse(&format!(r#"{{"orders":"[]","closed":{},"desks":[{{"dir":"C:/repo","panes":[[{}],[]]}}]}}"#,marks(&tag,"deleted"),row("one",1,""))).unwrap();
    let now=Json::parse(&format!(r#"{{"orders":"[]","catalogStamp":9,"closed":{},"desks":[{{"dir":"C:/repo","home":"C:/main","panes":[[{}],[]]}}]}}"#,marks(&identity(Path::new("C:/repo"),"Claude","kept"),"kept"),row("two",1,""))).unwrap();
    let index=Json::parse(&format!(r#"{{"stamp":9,"gone":[{}],"catalog":[]}}"#,quote(&tag))).unwrap();
    let out=join(old,&now,Some(&index));
    assert_eq!((out.get("closed").arr().len(),out.get("notes").arr().len()),(1,1));
    assert!(out.get("closed").arr()[0].arr()[0].str().unwrap().ends_with("|kept") && out.get("notes").arr()[0].arr()[0].str()==Some("Claude|kept"));
    assert_eq!(value(&out.get("desks").arr()[0],"home"),"C:/main");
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
