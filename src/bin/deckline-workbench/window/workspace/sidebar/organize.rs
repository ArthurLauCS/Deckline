//! 点击和拖放共用行命中，按下到松开用目录身份核对，防止异步扫描重排后点错。
use super::*;

pub(super) struct Gesture {
    pub source:Key,
    pub cursor:(f32,f32),
    origin:(f32,f32),
    pub dragging:bool,
    pub landing:Option<(usize,DropTo)>,
}

pub(super) enum Command {
    Toggle(Key),FoldAll,Pin(String),Rename(Key),New(String),Split(String),Out(String),
    Tuck(String),Remove(String),Icon(String,String),Color(String,Option<usize>),
    Place(Key,DropTo),Accept,Cancel,Undo,Jump(Target),Open(PathBuf,usize),
}

pub(super) struct Shift {
    pub offset:f32,
    pub appear:bool,
    pub rotate:bool,
    pub release:Option<(f32,f32)>,
}

impl Sidebar {
    pub(super) fn hit(&self,x:f32,y:f32) -> Option<usize> {
        if !self.expanded() || !(0. ..self.project_width()).contains(&x) || !(TOP..self.project_end()).contains(&y) { return None }
        let index=self.row_index(((y-TOP)/self.row_height()) as usize);
        (index<self.shelf.rows.len()).then_some(index)
    }

    pub(super) fn hit_selected(&self) -> Option<usize> {
        let selected=key(&self.selected);
        let idx=self.list.iter().position(|p|p.trees.iter().any(|t|key(&t.dir)==selected))?;
        self.shelf.rows.iter().position(|&r|self.shelf.contains(r,idx))
    }

    pub(super) fn row_at(&self,x:f32,y:f32) -> Option<Row> {
        self.shelf.rows.get(self.hit(x,y)?).copied()
    }

    fn landing(&self,source:&Key,x:f32,y:f32) -> Option<(usize,DropTo)> {
        let row=self.row_at(x,y)?;
        let target=self.shelf.identity(row);
        if source==&target { return None }
        let frac=((y-TOP)/self.row_height()).fract();
        let after=frac>=0.5;
        let middle=(0.23..0.77).contains(&frac);
        let destination=match target {
            Key::Group(group) if middle && matches!(source,Key::Project(_))=>DropTo::Into { group,anchor:None },
            Key::Project(id) if self.shelf.pins.contains(&id)=>return None,
            Key::Project(id) if let Some(group)=self.shelf.deck.group_of(&id)=>{
                if matches!(source,Key::Group(_)) { return None }
                DropTo::Into { group:group.into(),anchor:Some((id,after)) }
            }
            Key::Project(id) if middle && matches!(source,Key::Project(_))=>DropTo::Merge(id),
            anchor=>DropTo::Root { anchor,after },
        };
        Some((self.hit(x,y)?,destination))
    }

    pub(super) fn sync_drag(&mut self,x:f32,y:f32) -> bool {
        let Some(mut gesture)=self.gesture.take() else { return false };
        let (ox,oy)=gesture.origin;
        let mut changed=false;
        if gesture.dragging || (x-ox).abs().max((y-oy).abs())>=5. {
            let landing=self.landing(&gesture.source,x,y);
            changed=gesture.cursor!=(x,y) || gesture.landing!=landing || !gesture.dragging;
            if gesture.landing!=landing { self.motion.start(self.hwnd); }
            gesture.cursor=(x,y);
            gesture.dragging=true;
            gesture.landing=landing;
        }
        self.gesture=Some(gesture);
        changed
    }

    fn organize(&mut self,cmd:Command) {
        // 只记录屏幕上能看到的行。动画期间点击、滚动会立即使用最终位置。
        let old=(0..self.capacity()).filter_map(|slot| {
            let row=*self.shelf.rows.get(self.row_index(slot))?;
            Some((self.shelf.identity(row),slot))
        }).collect::<Vec<_>>();
        let movable=matches!(&cmd,Command::Place(..)|Command::Tuck(_)|Command::New(_)|Command::Out(_)|Command::Pin(_)|Command::Split(_));
        let accepting=matches!(&cmd,Command::Accept);
        let shelf=&mut self.shelf;
        let before=(shelf.deck.clone(),shelf.pins.clone());
        let mut rename=None;
        let mut focus=None;
        self.notice.clear();
        match cmd {
            Command::Undo=>{
                let Some((deck,pins,_))=self.undo.take() else { return };
                shelf.deck=deck;
                shelf.pins=pins;
                self.naming=None;
                { let text=crate::language::tr("已撤销整理","Organization undone"); self.notice=text.into(); self.notice_tone=Some((text.into(),Tone::Good)); }
                unsafe { let _=KillTimer(Some(self.hwnd),UNDO); }
            }
            Command::Toggle(id)=>{ shelf.deck.toggle(&id); focus=Some(id); }
            Command::FoldAll=>{
                let fold=shelf.deck.groups().any(|g|!g.folded);
                for item in &mut shelf.deck.items { if let crate::deck::Item::Group(g)=item { g.folded=fold; } }
                self.top=0;
            }
            Command::Pin(id)=>{
                shelf.pin(&id);
                focus=Some(Key::Project(id));
            }
            Command::Tuck(id)=>{
                if let Some(group)=shelf.tuck(&id) { focus=Some(Key::Group(group)); { let text=crate::language::tr("已收进「不常用」","Moved to Infrequent"); self.notice=text.into(); self.notice_tone=Some((text.into(),Tone::Good)); } }
            }
            Command::Icon(id,name)=>{
                if name.is_empty() { shelf.icons.remove(&id); } else { shelf.icons.insert(id,name); }
                self.save_later();
                return
            }
            Command::Color(id,value)=>{
                if let Some(n)=value { shelf.colors.insert(id,n); }
                else { shelf.colors.remove(&id); }
                self.save_later();
                return
            }
            Command::Place(source,to)=>{
                let merge=matches!(to,DropTo::Merge(_));
                if !shelf.place(&source,&to) { return }
                if let Key::Project(id)=&source && merge { rename=shelf.deck.group_of(id).map(String::from); }
                focus=Some(source);
            }
            Command::Out(id)=>{ shelf.deck.ungroup(&id); focus=Some(Key::Project(id)); }
            Command::Split(id)=>{ shelf.deck.split(&id); }
            Command::New(id)=>{
                shelf.pins.retain(|p|p!=&id);
                shelf.deck.ungroup(&id);
                rename=shelf.deck.new_group(&|p|p==id);
                focus=rename.clone().map(Key::Group);
            }
            Command::Rename(Key::Group(id))=>rename=Some(id),
            Command::Rename(Key::Project(id))=>{
                if let Some(&i)=shelf.by_id.get(&id) {
                    self.naming=Some(Key::Project(id));
                    self.rename.replace(self.project_name(i));
                }
                return
            }
            Command::Accept=>{
                let text=self.rename.text();
                match self.naming.take() {
                    Some(Key::Group(id))=>{
                        shelf.deck.rename(&id,&text);
                        if let Some((snapshot,_,label))=&mut self.undo {
                            if snapshot.groups().any(|g|g.id==id) { snapshot.rename(&id,&text); }
                            else if let Some(g)=shelf.deck.groups().find(|g|g.id==id) { *label=format!("{}「{}」",crate::language::tr("已放入","Moved to "),shelf::group_label(&g.name)); }
                        }
                        focus=Some(Key::Group(id));
                    }
                    Some(Key::Project(id))=>{
                        let Some(&i)=shelf.by_id.get(&id) else { return };
                        let title=text.trim().replace(['\r','\n'],"");
                        if title.is_empty() || title==self.list[i].title { shelf.aliases.remove(&id); }
                        else { shelf.aliases.insert(id,title); }
                        self.label_projects();
                        self.reveal();
                        refresh_panes();
                        self.save_later();
                        return
                    }
                    None=>return,
                }
            }
            Command::Cancel=>{ self.naming=None; return }
            Command::Remove(id)=>{
                shelf.hidden.insert(id);
                let list=std::mem::take(&mut self.list);
                self.update(list);
                self.set_notice(crate::language::tr("已移除，会话都还在。再打开这个文件夹就回来","Removed. Its chats are kept. Open the folder again to bring it back"),Tone::Good);
                self.save_later();
                return
            }
            Command::Jump(_)|Command::Open(_,_)=>return,
        }
        if let Some(id)=rename && let Some(g)=shelf.deck.groups().find(|g|g.id==id) {
            self.naming=Some(Key::Group(id));
            self.rename.replace(&g.name);
        }
        if before.0==self.shelf.deck && before.1==self.shelf.pins { return }
        self.shelf.arrange(&self.found.0,!self.query.is_empty());
        self.pulse=None;
        if let Some(target)=&focus && let Some(i)=self.shelf.rows.iter().position(|&r|self.shelf.identity(r)==*target) {
            self.reveal_row(i);
            self.pulse=Some(i);
        }
        if movable {
            let group=match &focus {
                Some(Key::Project(id))=>self.shelf.deck.group_of(id),
                Some(Key::Group(id))=>Some(id.as_str()),
                None=>None,
            };
            let label=self.shelf.deck.groups().find(|g|Some(g.id.as_str())==group)
                .map_or_else(||crate::language::tr("项目已整理","Projects organized").to_owned(),|g|format!("{}「{}」",crate::language::tr("已放入","Moved to "),shelf::group_label(&g.name)));
            self.undo=Some((before.0.clone(),before.1,label));
            unsafe { SetTimer(Some(self.hwnd),UNDO,5500,None); }
        } else if !accepting { self.undo=None; }
        self.top=self.top.min(self.shelf.rows.len().saturating_sub(self.capacity()));
        self.shift=(0..self.capacity()).map_while(|slot|{
            let row=*self.shelf.rows.get(self.row_index(slot))?;
            let id=self.shelf.identity(row);
            let from=old.iter().find(|(key,_)|*key==id).map(|(_,i)|*i);
            let offset=from.map_or(-0.72,|i|i as f32-slot as f32);
            let rotate=matches!(id,Key::Group(_)) && before.0.is_folded(&id)!=self.shelf.deck.is_folded(&id);
            Some(Shift { offset:offset.clamp(-4.,4.),appear:from.is_none(),rotate,release:None })
        }).collect();
        self.motion.reflow(self.hwnd);
        if self.motion.progress()>=1. { self.shift.clear(); }
        self.hover=None;
        self.save_later();
    }

    pub(super) fn save_later(&mut self) {
        if !cfg!(test) {
            self.dirty=true;
            if unsafe { SetTimer(Some(self.hwnd),SAVE,300,None) }==0 { self.flush(); }
        }
    }
}

pub(super) fn apply(cmd:Command) {
    if let Command::Open(path,side)=cmd { run_action(Action::OpenIn(path,side)); return }
    if let Command::Jump(t)=cmd { run_action(Action::Visit(t)); return }
    if let Command::Remove(id)=&cmd && let Err(reason)=leave(id) { return error(reason) }
    let editing=matches!(&cmd,Command::Accept|Command::Cancel|Command::Undo);
    let Some((hwnd,naming))=access(|b| { b.organize(cmd); (b.hwnd,b.naming.is_some()) }) else { return };
    redraw();
    if naming || editing {
        unsafe { let _=UpdateWindow(hwnd); }
        if naming { access(|b|b.rename.focus(true)); }
        else { unsafe { let _=SetFocus(Some(hwnd)); } }
    }
}

/// 还有事没完：在答、在等确认、在协作、排着队，或者「顺便问」没答完。
fn unfinished(a:&App)->bool {
    let [asks,_,running]=activity(a);
    asks+running>0 || (0..=a.sessions.others.len()).map(|i|a.slot(i)).any(|c|c.working() || c.stopping || c.queued() || c.relay.live() || c.tasks.pending().is_some() || a.btw_running(c))
}

/// 从侧边栏移除项目之前：里面不能有还在忙的会话，正看着它的先回到另一个最近用过的项目。
fn leave(id:&str)->std::result::Result<(),&'static str> {
    use crate::language::tr;
    let Some((busy,lost,here,next))=access(|b|{
        let mine=|dir:&Path|b.tree_index.get(&key(dir)).is_some_and(|&(i,_)|b.shelf.ids[i]==id);
        // 窗口正在处理别的消息、看不到里面的，按有处理。
        let any=|check:fn(&App)->bool|DESKS.with_borrow(|ds|ds.iter().filter(|d|mine(&d.dir)).flat_map(|d|&d.apps).any(|a|a.try_borrow().map_or(true,|a|check(&a))));
        let gone=b.shelf.by_id.get(id).is_some_and(|&i|!b.list[i].trees.iter().any(|t|projects::real(&t.dir).is_dir()));
        let lost=gone && any(|a|(0..=a.sessions.others.len()).any(|i|a.has_unsent(a.slot(i))));
        let next=dirs().into_iter().filter(|d|b.tree_index.contains_key(&key(d)) && !mine(d) && projects::real(d).is_dir()).max_by_key(|d|last_used(d));
        (any(unfinished),lost,mine(&b.selected),next)
    }) else { return Ok(()) };
    if busy { return Err(tr("还有会话在忙或等你确认，处理完再移除","A chat there is still working or waiting for you. Finish it first")) }
    // 文件夹不在了就没有地方能再打开它，移走等于丢了草稿。
    if lost { return Err(tr("文件夹已经不在，里面还有没发的草稿。清空草稿后再移除","The folder is gone and still holds an unsent draft. Clear the draft first")) }
    if !here { return Ok(()) }
    let next=next.ok_or(tr("先打开别的项目，再移除这一个","Open another project first, then remove this one"))?;
    open_in(next.clone(),None);
    if access(|b|key(&b.selected)==key(&next))==Some(true) { Ok(()) } else { Err(tr("没能换到别的项目，没有移除","Could not switch to another project. Nothing was removed")) }
}

pub(super) fn key_down(msg:&MSG,ctrl:bool) -> bool {
    if msg.wParam.0==27 && let Some(hwnd)=access(|b|{
        if b.gesture.is_none() && b.tree_drag.is_none() { return None }
        b.gesture=None;
        b.tree_drag=None;
        b.drop_side=None;
        Some(b.hwnd)
    }).flatten() {
        unsafe { if GetCapture()==hwnd { let _=ReleaseCapture(); } }
        refresh_panes();
        redraw();
        return true
    }
    if access(|b|b.naming.is_some())!=Some(true) { return false }
    if ctrl && msg.wParam.0==0x4b { apply(Command::Accept); return false }
    if access(|b|b.rename.hwnd)!=Some(msg.hwnd) { return false }
    match msg.wParam.0 {
        13=>apply(Command::Accept),
        27=>apply(Command::Cancel),
        0x41 if ctrl=>access(|b|b.rename.focus(true)).unwrap_or(()),
        _=>return false,
    }
    true
}

pub(super) fn menu(id:Key,point:(f32,f32)) {
    if let Key::Project(path)=&id && access(|b|b.shelf.deck.has(path))!=Some(true) {
        return error(crate::language::tr("正在识别项目，读取完成后再整理","Wait for project scanning to finish"))
    }
    let Some(options)=access(|b| {
        let mut items:Vec<(String,Command)>=Vec::new();
        let s=&b.shelf;
        match &id {
            Key::Project(path)=>{
                let group=s.deck.group_of(path);
                let pin=if s.pins.contains(path) { crate::language::tr("取消置顶","Unpin") } else if group.is_some() { crate::language::tr("移出分组并置顶","Remove from group and pin") } else { crate::language::tr("置顶项目","Pin project") };
                items.push((pin.into(),Command::Pin(path.clone())));
                items.push((crate::language::tr("设置项目简称","Set short name").into(),Command::Rename(id.clone())));
                if let Some(&i)=s.by_id.get(path) && let Some(tree)=b.chosen_tree(i) {
                    if screens::single() { items.push((crate::language::tr("打开工作树","Open worktree").into(),Command::Open(tree.dir.clone(),panes::side()))); }
                    else {
                        for (side,label) in [crate::language::tr("打开工作树并定位左栏","Open worktree on left"),crate::language::tr("打开工作树并定位右栏","Open worktree on right")].iter().enumerate() {
                            items.push((label.to_string(),Command::Open(tree.dir.clone(),columns::at(side))));
                        }
                    }
                }
                if let Some(t)=s.by_id.get(path).and_then(|i|b.feed.shortcuts.get(i)) {
                    items.push((crate::language::tr("前往当前任务","Go to task").into(),Command::Jump(*t)));
                }
                items.push((crate::language::tr("新建分组并放入","Move to new group").into(),Command::New(path.clone())));
                items.push((crate::language::tr("收进「不常用」","Move to Infrequent").into(),Command::Tuck(path.clone())));
                if group.is_some() { items.push((crate::language::tr("移出分组","Remove from group").into(),Command::Out(path.clone()))); }
                for g in s.deck.groups().filter(|g|Some(g.id.as_str())!=group) {
                    items.push((shelf::group_label(&g.name).to_owned(),Command::Place(id.clone(),DropTo::Into { group:g.id.clone(),anchor:None })));
                }
                items.push((crate::language::tr("从侧边栏移除","Remove from sidebar").into(),Command::Remove(path.clone())));
            }
            Key::Group(group)=>{
                let label=if s.deck.is_folded(&id) { crate::language::tr("展开分组","Expand group") } else { crate::language::tr("收起分组","Collapse group") };
                items.push((label.into(),Command::Toggle(id.clone())));
                items.push((crate::language::tr("重命名分组","Rename group").into(),Command::Rename(id.clone())));
                items.push((crate::language::tr("解散分组，保留项目","Ungroup and keep projects").into(),Command::Split(group.clone())));
            }
        }
        items
    }) else { return };
    if menu::open(id,options,point).is_err() { error(crate::language::tr("无法打开项目菜单","Cannot open project menu")); }
}

fn destination(hwnd:HWND,lp:LPARAM) -> Option<usize> {
    let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    unsafe {
        if !ClientToScreen(hwnd,&mut pt).as_bool() { return None }
        let target=WindowFromPoint(pt);
        panes::visible()?.iter().position(|p|p.hwnd==target || IsChild(p.hwnd,target).as_bool())
    }
}

pub(super) fn pointer(hwnd:HWND,msg:u32,lp:LPARAM) {
    let Some((x,y))=access(|b|(lp.0 as i16 as f32/b.scale,(lp.0>>16) as i16 as f32/b.scale)) else { return };
    let mut dirty=true;
    let action=access(|b| {
        let row=b.row_at(x,y);
        match msg {
            WM_LBUTTONDOWN=>{
                unsafe { SetTimer(Some(hwnd),94,100,None); }
                b.motion.push(hwnd,b.hover_control(x,y));
                b.shift.clear();
                if let Some(path)=b.tree_at(x,y) {
                    b.tree_drag=Some((path,x,y,false));
                    unsafe { SetCapture(hwnd); }
                    return None
                }
                if let Some(row)=row && x<b.project_width()-34. && b.query.is_empty() {
                    b.gesture=Some(Gesture { source:b.shelf.identity(row),origin:(x,y),cursor:(x,y),dragging:false,landing:None });
                    unsafe { SetCapture(hwnd); }
                    return None
                }
                return b.click(x,y)
            }
            WM_MOUSEMOVE=>{
                let hover=b.hit(x,y);
                let control=b.hover_control(x,y);
                let l=b.layout();
                let day=if b.expanded() { heat::Heat::hit(x,y-l.heatmap,b.project_width(),l.footer-l.heatmap) } else { None };
                dirty=b.hover!=hover || day!=b.heat.hover;
                b.heat.hover=day;
                if dirty {
                    if b.hover.is_none() {
                        let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:hwnd,..Default::default() };
                        unsafe { let _=TrackMouseEvent(&mut track); }
                    }
                    b.hover=hover;
                    if b.shift.is_empty() {
                        b.pulse=None;
                        if hover.is_some() && b.gesture.is_none() { b.motion.start(hwnd); }
                    }
                }
                dirty|=b.motion.hover(hwnd,control);
                dirty|=b.sync_drag(x,y);
                if let Some((_,ox,oy,dragging))=&mut b.tree_drag {
                    *dragging|=(x-*ox).abs().max((y-*oy).abs())>=5.;
                }
                if b.tree_drag.as_ref().is_some_and(|t|t.3) || b.gesture.as_ref().is_some_and(|g|g.dragging && matches!(g.source,Key::Project(_))) {
                    let target=destination(hwnd,lp);
                    if b.drop_side!=target {
                        b.drop_side=target;
                        dirty=true;
                        refresh_panes();
                    }
                }
            }
            WM_LBUTTONUP=>{
                b.motion.release();
                let side=b.drop_side.take();
                if side.is_some() { refresh_panes(); }
                if let Some((path,_,_,dragging))=b.tree_drag.take() {
                    if !dragging { return (b.tree_at(x,y).as_ref()==Some(&path)).then_some(Action::Open(path)) }
                    return side.filter(|_|destination(hwnd,lp)==side).map(|i|Action::OpenIn(path,i))
                }
                let drag=b.gesture.take()?;
                if drag.dragging {
                    if let Some(i)=side && destination(hwnd,lp)==side && let Key::Project(id)=&drag.source {
                        let tree=b.chosen_tree(*b.shelf.by_id.get(id)?)?;
                        return Some(Action::OpenIn(tree.dir.clone(),i))
                    }
                    if drag.landing!=b.landing(&drag.source,x,y) { return None }
                    let (_,to)=drag.landing?;
                    return Some(Action::Organize(Command::Place(drag.source,to)))
                }
                if b.shelf.identity(row?)==drag.source && b.row_at(drag.origin.0,drag.origin.1)==row { return b.click(drag.origin.0,drag.origin.1) }
            }
            WM_RBUTTONUP=>return b.chat_options(x,y).or_else(||row.map(|row|Action::Options(b.shelf.identity(row),(x,y)))),
            WM_CAPTURECHANGED|WM_CANCELMODE=>{
                b.motion.release();
                b.gesture=None;
                b.tree_drag=None;
                if b.drop_side.take().is_some() { refresh_panes(); }
            }
            _=>{ b.heat.hover=None; b.hover=None; b.motion.hover(hwnd,None); }
        }
        None
    }).flatten();
    if matches!(msg,WM_LBUTTONUP|WM_CANCELMODE) && unsafe { GetCapture()==hwnd } { unsafe { let _=ReleaseCapture(); } }
    let placed=matches!(action,Some(Action::Organize(Command::Place(..))));
    if let Some(action)=action { run_action(action); }
    if placed {
        access(|b| {
            if let Some(slot)=(0..b.shift.len()).find(|&slot|Some(b.row_index(slot))==b.pulse) {
                b.shift[slot].release=Some((x,y));
            }
        });
    }
    if dirty { redraw(); }
}
