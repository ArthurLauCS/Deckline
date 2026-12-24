use super::*;
use inventory::{Place,Skill};
use super::super::tests::TestWindow;

fn skill(name:&str,place:usize,loads:[Load;3],path:Option<&Path>)->Skill {
    Skill { name:name.into(),about:format!("{name} 的介绍"),path:path.map(|p|p.join(name).join("SKILL.md")),place,loads,intro:30,body:900,link:None,touched:Some(1_700_000_000),twins:0 }
}

/// 不读真实的用户目录，清单直接放进去。
fn opened()->(HWND,HWND) {
    let (frame,_)=build().unwrap();
    sidebar::install(frame).unwrap();
    unsafe { SetWindowPos(frame,None,0,0,1500,900,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    screens::resize().unwrap();
    open(Tab::Skills).unwrap();
    let root=std::env::temp_dir().join("deckline-center-none");
    let set=|list:[bool;3]|list.map(|b|if b { Load::Yes } else { Load::No });
    access(|p|{
        p.serial+=1;
        p.disk=Inventory { places:vec![Place { label:"Claude 用户技能".into(),path:Some(root.join("a")),readers:[false,true,false],team:false },Place { label:"共用".into(),path:Some(root.join("b")),readers:[true,false,true],team:false }],
            skills:vec![skill("zoo",0,set([false,true,false]),Some(&root)),skill("alpha",0,[Load::No,Load::Off,Load::No],Some(&root)),skill("review",0,set([false,true,false]),Some(&root)),skill("draw",1,set([true,false,true]),None)] };
        p.loaded=true;
        p.picked=None;
        p.merge();
    });
    let page=window().unwrap();
    paint(page);
    (frame,page)
}

fn paint(page:HWND) { unsafe { let _=InvalidateRect(Some(page),None,false); let _=RedrawWindow(Some(page),None,None,RDW_INVALIDATE|RDW_UPDATENOW); } access(|p|p.draw()).unwrap().unwrap(); }

/// 按画出来的位置点，点不到就是画面上没有。
fn press(page:HWND,want:&Act) {
    paint(page);
    let at=access(|p|p.hits.iter().rev().find(|h|h.1==*want).map(|h|{ let [x,y,w,h]=h.0; (((y+h/2.)*p.scale) as isize)<<16|((x+w/2.)*p.scale) as isize })).flatten().unwrap_or_else(||panic!("画面上没有 {want:?}"));
    unsafe { SendMessageW(page,WM_LBUTTONDOWN,Some(WPARAM(1)),Some(LPARAM(at))); SendMessageW(page,WM_LBUTTONUP,None,Some(LPARAM(at))); }
}

fn names()->Vec<String> { access(|p|p.rows.iter().filter_map(|r|if let Row::Item(i)=r { Some(p.all.skills[*i].name.clone()) } else { None }).collect()).unwrap() }
fn picked()->String { access(|p|p.all.skills[p.picked.unwrap()].name.clone()).unwrap() }

#[test]
fn the_page_takes_the_chat_area_and_gives_it_back() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    let pair=panes::visible().unwrap();
    let hidden=|h:HWND|unsafe { GetWindowLongW(h,GWL_STYLE) as u32&WS_VISIBLE.0==0 };
    assert!(pair.iter().all(|p|hidden(p.hwnd) && screens::covered(p.hwnd)) && !hidden(page));
    // 队友开工不会把用户正看着的这一页顶掉。
    screens::reveal_peer(pair[1].hwnd);
    assert!(is_open() && hidden(pair[1].hwnd));
    screens::resize().unwrap();
    assert!(hidden(pair[0].hwnd) && !hidden(page));
    // 从侧栏点会话就回到会话。
    panes::show(0,true);
    assert!(!is_open() && !hidden(pair[0].hwnd) && !screens::covered(pair[0].hwnd) && !unsafe { IsWindow(Some(page)).as_bool() });
    open(Tab::Context).unwrap();
    press(window().unwrap(),&Act::Close);
    assert!(!is_open() && !hidden(pair[0].hwnd));
}

#[test]
fn skills_can_be_filtered_searched_and_walked_with_the_keyboard() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    assert_eq!(names(),["review","zoo","alpha","draw"],"谁都用不了的排在组里最后");
    assert_eq!(picked(),"review");
    press(page,&Act::Filter(Filter::Agent(0)));
    assert_eq!((names(),picked()),(vec!["draw".to_owned()],"draw".to_owned()));
    press(page,&Act::Filter(Filter::Off));
    assert_eq!(names(),["alpha"]);
    press(page,&Act::Filter(Filter::Off));
    assert_eq!(names().len(),4,"再点一次取消筛选");
    press(page,&Act::Fold(0));
    assert_eq!(names(),["draw"]);
    let query=access(|p|p.query.hwnd).unwrap();
    unsafe { SetWindowTextW(query,w!("介绍 zo")).unwrap(); SendMessageW(page,WM_COMMAND,Some(WPARAM(0x300<<16)),Some(LPARAM(query.0 as isize))); }
    assert_eq!(names(),["zoo"],"搜索时不管折叠，几个词都要对上");
    unsafe { SetWindowTextW(query,w!("")).unwrap(); SendMessageW(page,WM_COMMAND,Some(WPARAM(0x300<<16)),Some(LPARAM(query.0 as isize))); }
    press(page,&Act::Fold(0));
    access(|p|{ p.step(-9); p.step(1); });
    assert_eq!(picked(),"zoo");
}

#[test]
fn a_skill_can_be_kept_for_teams_or_assigned_to_a_teammate() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    press(page,&Act::Isolate("review".into(),true));
    assert!(team_skills().contains(&"review".to_owned()) && access(|p|p.team.contains(&"review".to_owned())).unwrap());
    press(page,&Act::Isolate("review".into(),false));
    assert!(!team_skills().contains(&"review".to_owned()));
    press(page,&Act::Lead(0));
    assert_eq!(crate::roles::load()[0].skills.iter().map(|s|s.name.as_str()).collect::<Vec<_>>(),["review"]);
    press(page,&Act::Tab(Tab::Roles));
    press(page,&Act::Duty(1,Duty::Review));
    press(page,&Act::ReadOnly(1));
    let note=access(|p|p.notes[2].hwnd).unwrap();
    unsafe { SetWindowTextW(note,w!("只查官方文档")).unwrap(); SendMessageW(page,WM_COMMAND,Some(WPARAM(0x200<<16)),Some(LPARAM(note.0 as isize))); }
    let roles=crate::roles::load();
    assert!(roles[1].read_only && roles[1].duty==Duty::Review && roles[2].note=="只查官方文档");
    press(page,&Act::Unread(0,0));
    assert!(crate::roles::load()[0].skills.is_empty());
    // 选了流程，当前会话跟着换。
    press(page,&Act::Flow(Some(Flow::Compare)));
    let main=panes::visible().unwrap()[0].hwnd;
    assert_eq!(with_app(main,|a|a.chat.flow).unwrap(),Some(Flow::Compare));
}

#[test]
fn everything_fits_from_the_narrowest_window_up() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    for width in [520,640,820,1000,1300,1900] {
        unsafe { SetWindowPos(frame,None,0,0,width,900,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
        screens::resize().unwrap();
        for tab in [Tab::Skills,Tab::Roles,Tab::Context] {
            act(Act::Tab(tab));
            paint(page);
            access(|p|{
                let w=p.size.0 as f32/p.scale;
                for ([x,_,width,_],act) in &p.hits { assert!(*x>=-1. && x+width<=w+1.,"{width} {tab:?} {act:?} 超出窗口 {w}"); }
                // 标签、刷新和关闭互不重叠。
                let head=p.hits.iter().filter(|h|h.0[1]<40. && matches!(h.1,Act::Tab(_)|Act::Refresh|Act::Close)).map(|h|h.0).collect::<Vec<_>>();
                for (i,a) in head.iter().enumerate() { for b in &head[i+1..] { assert!(a[0]+a[2]<=b[0]+0.5 || b[0]+b[2]<=a[0]+0.5,"{width}"); } }
            });
        }
    }
}
