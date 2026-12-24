use super::*;
use inventory::{Place,Skill};
use view::{PAD,HEAD};
use super::super::tests::TestWindow;
use sidebar::{settings::Setting,shelf::Reminders};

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
        for tab in Tab::ALL {
            act(Act::Tab(tab));
            paint(page);
            access(|p|{
                let w=p.size.0 as f32/p.scale;
                for ([x,_,width,_],act) in &p.hits { assert!(*x>=-1. && x+width<=w+1.,"{width} {tab:?} {act:?} 超出窗口 {w}"); }
                // 标签、刷新和关闭互不重叠。
                let head=p.hits.iter().filter(|h|h.0[1]<40. && matches!(h.1,Act::Tab(_)|Act::Refresh|Act::Close)).map(|h|h.0).collect::<Vec<_>>();
                assert!(p.hits.iter().any(|h|h.1==Act::Tab(tab)),"{width} 当前标签 {tab:?} 看得见");
                for (i,a) in head.iter().enumerate() { for b in &head[i+1..] { assert!(a[0]+a[2]<=b[0]+0.5 || b[0]+b[2]<=a[0]+0.5,"{width}"); } }
            });
        }
    }
}

#[test]
fn the_team_page_speaks_for_the_chat_in_use_and_not_for_the_default() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    let pair=panes::visible().unwrap();
    // 新会话默认用团队，不等于正看着的这条也是团队。
    remember_flow(Some(Flow::Compare));
    for p in pair { with_app(p.hwnd,|a|a.chat.flow=None); }
    press(page,&Act::Tab(Tab::Roles));
    assert_eq!(access(|p|p.flow).unwrap(),None);
    panes::settle_on(1);
    press(page,&Act::Flow(Some(Flow::Build)));
    paint(page);
    let flow=|i:usize|with_app(pair[i].hwnd,|a|a.chat.flow).unwrap();
    assert_eq!((flow(0),flow(1),access(|p|p.flow).unwrap()),(None,Some(Flow::Build),Some(Flow::Build)));
    // 临时会话没有团队。
    press(page,&Act::Flow(None));
    with_app(pair[1].hwnd,|a|a.chat.temporary=true);
    press(page,&Act::Flow(Some(Flow::Build)));
    assert_eq!(flow(1),None);
    assert!(!access(|p|p.hint.clone()).unwrap().is_empty());
}

#[test]
fn the_clients_are_asked_once_a_page_needs_them_and_the_log_is_read_again() {
    let (frame,_)=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    open(Tab::Look).unwrap();
    assert_eq!(access(|p|p.serial).unwrap(),0,"只看外观不用去问");
    act(Act::Tab(Tab::Skills));
    act(Act::Tab(Tab::Context));
    assert_eq!(access(|p|p.serial).unwrap(),1);
    drop(_window);
    let (frame,_)=opened();
    let _window=TestWindow(frame);
    // 刷新以后选中的没变，更新记录也要重新读，不能停在「正在读」。
    let id=access(|p|{ p.load(); p.serial }).unwrap();
    assert!((0..200).any(|_|{ std::thread::sleep(std::time::Duration::from_millis(10)); access(|p|p.rx.try_iter().any(|(i,n)|i==id && matches!(n,News::Log(..)))).unwrap() }));
}

#[test]
fn wrapped_flow_buttons_push_the_cards_down_and_scrolling_keeps_the_height() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    access(|p|for w in [300.,380.,480.,520.,560.,900.] {
        let modes=p.modes(w);
        assert!(modes.iter().all(|m|m.1>=PAD && m.1<w-PAD));
        // 按钮下面依次是说明、「职责」标题，再往下才是三家。
        assert!(p.cards(w)[0].y>=HEAD+46.+modes.last().unwrap().2+34.+36.+24.,"{w}");
    });
    unsafe { SetWindowPos(frame,None,0,0,1000,420,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    screens::resize().unwrap();
    press(page,&Act::Tab(Tab::General));
    paint(page);
    let tall=access(|p|p.tall[4]).unwrap();
    access(|p|p.top[4]=90.);
    paint(page);
    assert_eq!(access(|p|(p.tall[4],p.top[4])).unwrap(),(tall,90.));
}

#[test]
fn a_note_scrolled_out_of_sight_is_still_saved() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    press(page,&Act::Tab(Tab::Roles));
    let note=access(|p|p.notes[2].hwnd).unwrap();
    unsafe {
        SetWindowTextW(note,w!("滚走也要存")).unwrap();
        // 正在画的时候失去焦点，这一页还借着。
        access(|_|SendMessageW(page,WM_COMMAND,Some(WPARAM(0x200<<16)),Some(LPARAM(note.0 as isize))));
        assert_ne!(crate::roles::load()[2].note,"滚走也要存");
        let mut m=MSG::default();
        while PeekMessageW(&mut m,Some(page),WM_COMMAND,WM_COMMAND,PM_REMOVE).as_bool() { DispatchMessageW(&m); }
    }
    assert_eq!(crate::roles::load()[2].note,"滚走也要存");
}

fn change(page:HWND,setting:Setting) { press(page,&Act::Set(setting)); }

#[test]
fn each_setting_takes_effect_at_once_and_shows_as_chosen() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    press(page,&Act::Tab(Tab::Look));
    change(page,Setting::Theme(Theme::Paper));
    change(page,Setting::Large(true));
    change(page,Setting::Prose(false));
    assert_eq!((PAL.theme(),SIZE.get().body,crate::style::PROSE.get()),(Theme::Paper,17.,false));
    change(page,Setting::Theme(Theme::Ink));
    assert_eq!((PAL.theme(),SIZE.get().body),(Theme::Ink,17.),"换主题不动字号");
    change(page,Setting::Motion(false));
    assert!(sidebar::settings::saved().still);
    change(page,Setting::Motion(false));
    assert!(sidebar::settings::saved().still,"点已经选中的那个不会切回去");
    change(page,Setting::Motion(true));
    change(page,Setting::English(true));
    assert!(crate::language::is_en());
    change(page,Setting::English(false));
    change(page,Setting::Large(false));
    change(page,Setting::Prose(true));
    change(page,Setting::Theme(Theme::Warm));

    press(page,&Act::Tab(Tab::General));
    change(page,Setting::Steer(true));
    change(page,Setting::Archive(7));
    change(page,Setting::Remind(Reminders::Important));
    change(page,Setting::Sound(false));
    let now=sidebar::settings::saved();
    assert_eq!((now.redirect,now.archive,now.reminders,now.silent),(true,7,Reminders::Important,true));

    press(page,&Act::Tab(Tab::Layout));
    let right=columns::main_right();
    change(page,Setting::MainRight(!right));
    assert_eq!(columns::main_right(),!right);
    change(page,Setting::MainRight(right));
    change(page,Setting::Layout(1));
    assert!(is_open() && !screens::prefers_single(),"换布局时设置页还开着");
    change(page,Setting::Layout(0));
    assert!(screens::prefers_single());
}

#[test]
fn removing_a_folder_and_quitting_need_a_second_click() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    let dir=PathBuf::from(r"C:\example\folder");
    sidebar::settings::add_root(dir.clone());
    press(page,&Act::Tab(Tab::General));
    change(page,Setting::Forget(dir.clone()));
    assert!(sidebar::settings::saved().roots.contains(&dir),"第一下只问一声");
    // 中间去点别的，就要重新问。
    change(page,Setting::Archive(3));
    change(page,Setting::Forget(dir.clone()));
    assert!(sidebar::settings::saved().roots.contains(&dir));
    change(page,Setting::Forget(dir.clone()));
    assert!(!sidebar::settings::saved().roots.contains(&dir));
    press(page,&Act::Tab(Tab::About));
    change(page,Setting::Quit);
    assert_eq!(access(|p|p.armed.clone()).unwrap(),Some(Act::Set(Setting::Quit)));
    press(page,&Act::Tab(Tab::Look));
    assert!(access(|p|p.armed.is_none()).unwrap());
}
