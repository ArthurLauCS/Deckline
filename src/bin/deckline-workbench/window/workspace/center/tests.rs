use super::*;
use inventory::{Place,Skill};
use view::{PAD,HEAD,NAV};
use super::super::tests::TestWindow;
use sidebar::{settings::Setting,shelf::Reminders};

fn skill(name:&str,place:usize,loads:[Load;3],path:Option<&Path>)->Skill {
    Skill { name:name.into(),about:format!("{name} 的介绍"),path:path.map(|p|p.join(name).join("SKILL.md")),place,loads,intro:30,body:900,link:None,touched:Some(1_700_000_000),twins:0,shared:vec![] }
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
    sized(page,1200,860);
    paint(page);
    (frame,page)
}

/// 让内容区正好这么大，左边那一列另算。
fn sized(page:HWND,width:i32,height:i32) {
    unsafe {
        let (mut outer,mut inner)=(RECT::default(),RECT::default());
        GetWindowRect(page,&mut outer).unwrap();
        GetClientRect(page,&mut inner).unwrap();
        let extra=[(outer.right-outer.left)-inner.right,(outer.bottom-outer.top)-inner.bottom];
        SetWindowPos(page,None,0,0,width+NAV as i32+extra[0],height+extra[1],SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap();
    }
}

fn paint(page:HWND) { unsafe { let _=InvalidateRect(Some(page),None,false); let _=RedrawWindow(Some(page),None,None,RDW_INVALIDATE|RDW_UPDATENOW); } access(|p|p.draw()).unwrap().unwrap(); }

/// 按画出来的位置点，点不到就是画面上没有。
fn press(page:HWND,want:&Act) {
    paint(page);
    let at=access(|p|p.hits.iter().rev().find(|h|h.1==*want).map(|h|{ let [x,y,w,h]=h.0; (((y+h/2.)*p.scale) as isize)<<16|((x+NAV+w/2.)*p.scale) as isize })).flatten().unwrap_or_else(||panic!("画面上没有 {want:?}"));
    unsafe { SendMessageW(page,WM_LBUTTONDOWN,Some(WPARAM(1)),Some(LPARAM(at))); SendMessageW(page,WM_LBUTTONUP,None,Some(LPARAM(at))); }
}

fn names()->Vec<String> { access(|p|p.rows.iter().filter_map(|r|if let Row::Item(i)=r { Some(p.all.skills[*i].name.clone()) } else { None }).collect()).unwrap() }
fn picked()->String { access(|p|p.all.skills[p.picked.unwrap()].name.clone()).unwrap() }

#[test]
fn settings_open_in_their_own_window_and_leave_the_chats_alone() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    let pair=panes::visible().unwrap();
    let shown=|h:HWND|unsafe { GetWindowLongW(h,GWL_STYLE) as u32&WS_VISIBLE.0!=0 };
    unsafe {
        assert_eq!((GetAncestor(page,GA_ROOT),GetWindow(page,GW_OWNER).unwrap()),(page,frame),"独立窗口，跟着主窗口走");
        assert!(GetWindowLongW(page,GWL_STYLE) as u32&(WS_CAPTION.0|WS_THICKFRAME.0)==WS_CAPTION.0|WS_THICKFRAME.0);
    }
    assert!(shown(pair[0].hwnd) && !screens::covered(pair[0].hwnd));
    // 换会话、换标签都不会把它关掉，再打开只是换到那一页。
    panes::show(0,true);
    open(Tab::Context).unwrap();
    assert_eq!((window(),access(|p|p.tab)),(Some(page),Some(Tab::Context)));
    // 关掉后记住位置，下次开在原处。
    let mut old=RECT::default();
    unsafe { SetWindowPos(page,None,40,30,900,640,SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); GetWindowRect(page,&mut old).unwrap(); SendMessageW(page,WM_CLOSE,None,None); }
    assert!(!is_open() && !unsafe { IsWindow(Some(page)).as_bool() } && shown(pair[0].hwnd));
    open(Tab::Look).unwrap();
    let mut now=RECT::default();
    unsafe { GetWindowRect(window().unwrap(),&mut now).unwrap(); }
    assert_eq!(now,old);
    // 那块屏幕没了，就回到主窗口所在的屏幕。
    close();
    sidebar::save_settings_place([-30000,-30000,900,640]);
    let [x,y,..]=bounds(frame);
    assert!(x>-20000 && y>-20000);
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
    for width in [480,640,820,1000,1300,1900] {
        sized(page,width,860);
        for tab in Tab::ALL {
            act(Act::Tab(tab));
            paint(page);
            access(|p|{
                let w=p.size.0 as f32/p.scale;
                for ([x,_,width,_],act) in &p.hits { assert!(if *x < -1. { matches!(act,Act::Tab(_)) && *x>=-NAV && x+width<=0. } else { *x>=-1. && x+width<=w-NAV+1. },"{width} {tab:?} {act:?} 超出窗口 {w}"); }
                // 左边每一页都看得见，互不重叠。
                let head=p.hits.iter().filter(|h|h.0[0]<0. || h.1==Act::Refresh).map(|h|h.0).collect::<Vec<_>>();
                for t in Tab::ALL { assert!(p.hits.iter().any(|h|h.1==Act::Tab(t)),"{width} 看得见 {t:?}"); }
                for (i,a) in head.iter().enumerate() { for b in &head[i+1..] { assert!(a[0]+a[2]<=b[0]+0.5 || b[0]+b[2]<=a[0]+0.5 || a[1]+a[3]<=b[1]+0.5 || b[1]+b[3]<=a[1]+0.5,"{width}"); } }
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
    assert_eq!(access(|p|(p.serial,p.asked)).unwrap(),(0,false),"只看外观不用读也不用问");
    act(Act::Tab(Tab::Start));
    act(Act::Tab(Tab::Hooks));
    assert_eq!(access(|p|(p.serial,p.asked)).unwrap(),(1,false),"技能和钩子在硬盘上，不用问三家");
    act(Act::Tab(Tab::Skills));
    act(Act::Tab(Tab::Context));
    assert_eq!(access(|p|(p.serial,p.asked)).unwrap(),(1,true));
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
    sized(page,1000,380);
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
    // 新项目先开的几家：点一下去掉，再点排到最后，最后一家去不掉。
    for (agent,left) in [("Claude",&["Codex","Gemini"][..]),("Claude",&["Codex","Gemini","Claude"]),("Codex",&["Gemini","Claude"]),("Gemini",&["Claude"]),("Claude",&["Claude"])] {
        change(page,Setting::Starter(agent));
        assert_eq!(sidebar::starters(),left);
    }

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

#[test]
fn a_client_can_sit_out_and_the_new_chat_flow_is_chosen_at_the_start() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    press(page,&Act::Tab(Tab::Start));
    press(page,&Act::Join(2,false));
    assert!(crate::roles::load()[2].paused && crate::members::trouble(2)==Some(crate::members::Trouble::Paused));
    assert!(crate::members::lineup().contains("Codex、Claude"));
    // 团队页上是同一个开关。
    press(page,&Act::Tab(Tab::Roles));
    press(page,&Act::Join(2,true));
    assert_eq!(crate::members::trouble(2),None);
    press(page,&Act::Tab(Tab::Start));
    change(page,Setting::Flow(Some(Flow::Review)));
    assert_eq!(sidebar::flow(),Some(Flow::Review));
    // 开一条团队会话：用平时的流程，现在这一家当队长。
    let main=panes::visible().unwrap()[0].hwnd;
    let (before,agent)=with_app(main,|a|(a.sessions.others.len(),a.chat.agent())).unwrap();
    press(page,&Act::TeamChat);
    let (after,now,flow)=with_app(main,|a|(a.sessions.others.len(),a.chat.agent(),a.chat.flow)).unwrap();
    assert!(after>=before && now==agent && flow==Some(Flow::Review));
    // 平时用单人的，开完这一条还是单人；开不成时原来那条不动。
    change(page,Setting::Flow(None));
    press(page,&Act::TeamChat);
    assert_eq!((with_app(main,|a|a.chat.flow).unwrap(),sidebar::flow()),(Some(Flow::Review),None));
    with_app(main,|a|{ a.chat.flow=None; a.chat.loading=true; });
    press(page,&Act::TeamChat);
    // 正在读记录也不挡着新开。
    assert_eq!((with_app(main,|a|a.chat.flow).unwrap(),sidebar::flow()),(Some(Flow::Review),None));
    // 要让 AI 代劳的说明只进输入框，不发出去。
    press(page,&Act::Ask(crate::kit::Help::Hook));
    let (draft,busy)=with_app(main,|a|(a.draft.text(),a.chat.busy)).unwrap();
    assert!(draft.contains("钩子") && draft.contains("hooks.json") && !busy);
}

#[test]
fn prompts_can_be_read_edited_and_put_back() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    let rules=Piece::Rules;
    let path=crate::profile::folder().unwrap().join("分工约定.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path,"只派给 Codex。").unwrap();
    press(page,&Act::Tab(Tab::Prompts));
    press(page,&Act::Open(rules));
    assert_eq!(access(|p|p.opened).unwrap(),Some(rules));
    press(page,&Act::Whole);
    paint(page);
    press(page,&Act::Restore(rules));
    assert_eq!(rules.state(),crate::kit::State::Edited,"第一下只问一声");
    press(page,&Act::Restore(rules));
    assert_eq!(rules.state(),crate::kit::State::Factory);
    assert!(!access(|p|p.hint.clone()).unwrap().is_empty());
    // 入门技能放进来以后，队长的说明里就有它们。
    let skill=Piece::Skill(0);
    assert_eq!(skill.state(),crate::kit::State::Absent);
    press(page,&Act::Starter);
    assert_eq!(skill.state(),crate::kit::State::Factory);
    assert!(crate::ask::guide(Flow::Auto,"Claude").contains(skill.name()));
    let _=std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn one_click_shares_a_skill_and_a_twin_can_be_replaced() {
    let (frame,page)=opened();
    let _window=TestWindow(frame);
    let home=std::env::temp_dir().join(format!("deckline-center-share-{}",std::process::id()));
    let _=std::fs::remove_dir_all(&home);
    let put=|p:&str,text:&str|{ let f=home.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f,text).unwrap(); };
    put(".claude/skills/fix/SKILL.md","---\nname: fix\ndescription: 修\n---\n新");
    put(".claude/skills/plan/SKILL.md","---\nname: plan\ndescription: 新的\n---\n新");
    put(".codex/skills/plan/SKILL.md","---\nname: plan\ndescription: 旧的\n---\n旧");
    let settle=||for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        access(|p|p.receive());
        if access(|p|p.loaded && p.scanned && !p.logs.is_empty()).unwrap() { break }
    };
    let read=||{ access(|p|{ p.home=home.clone(); p.dir=home.join("repo"); p.loaded=false; p.scanned=false; p.changed(); }); settle(); };
    read();
    let pick=|name:&str,claude:bool|{ access(|p|{ let i=p.all.skills.iter().position(|s|s.name==name && s.folder().unwrap().starts_with(home.join(".claude"))==claude).unwrap(); p.pick(Some(i)); }); settle(); };
    pick("fix",true);
    // 在后台做，做完自己重读一遍。
    let done=|ok:&dyn Fn()->bool|{
        assert!((0..600).any(|_|{ std::thread::sleep(std::time::Duration::from_millis(10)); access(|p|p.receive()); ok() && access(|p|p.loaded && !p.hint.contains("正在")).unwrap() }));
        for _ in 0..20 { std::thread::sleep(std::time::Duration::from_millis(10)); access(|p|p.receive()); }
    };
    press(page,&Act::Share);
    // 没做完以前再点一下，不会再做一遍，也不会报错。
    act(Act::Share);
    assert!(access(|p|p.busy && p.hint.contains("正在")).unwrap());
    let shared=home.join(".agents/skills/fix");
    done(&||share::is_link(&shared));
    assert!(access(|p|!p.busy && p.hint.contains("三家")).unwrap());
    pick("fix",true);
    paint(page);
    press(page,&Act::Unshare(shared.clone()));
    done(&||!shared.exists());
    assert!(home.join(".claude/skills/fix/SKILL.md").is_file());
    // 同名的两份：点两下，那份换成链接，旧内容留着。
    pick("plan",true);
    for _ in 0..200 { if access(|p|{ p.receive(); p.same.values().any(|v|*v==Some(false)) }).unwrap() { break } std::thread::sleep(std::time::Duration::from_millis(10)); }
    let other=home.join(".codex/skills/plan");
    press(page,&Act::Adopt(other.clone()));
    assert!(!share::is_link(&other));
    press(page,&Act::Adopt(other.clone()));
    done(&||share::is_link(&other));
    // 换了一个看，晚到的比较结果和旧的改动记录都不要。
    access(|p|{
        p.same.clear();
        p.shown=Some(1);
        p.tx.send((p.serial,News::Same(home.join("别的"),vec![(other.clone(),Some(true))]))).unwrap();
        p.tx.send((p.serial,News::Patch(home.join("别的"),1,Some("旧的".into())))).unwrap();
        p.receive();
        assert!(!p.same.contains_key(&other) && p.patch.is_none());
    });
    assert!( std::fs::read_to_string(other.join("SKILL.md")).unwrap().ends_with('新'));
    let old=crate::profile::folder().unwrap();
    assert_eq!(std::fs::read_dir(old.join("旧版")).unwrap().count(),1);
    std::fs::remove_dir(&other).unwrap();
    let _=std::fs::remove_dir_all(old);
    let _=std::fs::remove_dir_all(home);
}
