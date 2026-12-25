//! 设置页上每一项的当前值，以及点了以后真正做的事。
use super::*;
use crate::language::tr;

/// 设置页能改的每一项，带着要改成的值。
#[derive(Clone,Debug,PartialEq)]
pub(in crate::window::workspace) enum Setting {
    Theme(Theme),
    /// 主题跟着系统的深浅色走。
    System,
    Large(bool),
    Prose(bool),
    Motion(bool),
    English(bool),
    /// 窗口布局的第几项，和标题栏「窗口布局」同一份。
    Layout(usize),
    MainRight(bool),
    /// 改动栏常开。
    Review(bool),
    Lock(bool),
    Single(bool),
    ResetSizes,
    /// 标题栏时钟按哪个时区走，空的是本地时间。
    Zone(String),
    MoreZones,
    /// 新项目先开的几家里加上或去掉这一家。
    Starter(&'static str),
    /// 新会话开在 CLI 还是聊天，空的是跟上次一样；单人还是团队、用哪档权限。
    OpenAs(Option<bool>),
    /// 队友在 CLI 里还是聊天里干活：前一个是主对话在不在 CLI 里。
    Mates(bool,bool),
    Flow(Option<Flow>),
    Access(Permission),
    Steer(bool),
    Archive(u8),
    Remind(Reminders),
    Sound(bool),
    Editor(Editor),
    OpenWith,
    AddRoot,
    Forget(PathBuf),
    Rescan,
    CopyPath,
    Diagnostics,
    Quit,
}

/// 侧边栏存着的那几项现在是什么。
#[derive(Default)]
pub(in crate::window::workspace) struct Saved { pub system:bool,pub still:bool,pub redirect:bool,pub archive:u8,pub reminders:Reminders,pub silent:bool,pub editor:Editor,pub roots:Vec<PathBuf> }

pub(in crate::window::workspace) fn saved()->Saved {
    let system=follows_system();
    access(|b|Saved { system,still:b.shelf.still,redirect:b.shelf.redirect,archive:b.shelf.archive_days,reminders:b.shelf.reminders,silent:b.shelf.silent,editor:b.shelf.editor,roots:b.shelf.roots.clone() }).unwrap_or_default()
}

/// 版本、两边的构建时间和是否一致，给「关于」用。
pub(in crate::window::workspace) fn builds()->[String;3] { build_info(crate::bridge::online(),crate::bridge::caps()) }

/// 改动栏要不要常开。
pub(in crate::window::workspace) fn review()->bool { super::review() }

fn large()->bool { SIZE.get().body>METRICS.body }

/// 改一项设置，返回要在设置页上说的话，没什么可说就是空的。
pub(in crate::window::workspace) fn set(setting:Setting)->String {
    let unchanged=||tr("无法更新显示设置","Cannot update display settings").to_owned();
    let keep=|key:&str,value:&str|{ access(|b|{ b.shelf.reserved.insert(key.into(),value.into()); b.save_later(); }); };
    match setting {
        Setting::Theme(theme)=>if appearance(theme,large(),true).is_err() { return unchanged() },
        Setting::System=>{ keep("theme","system"); sync_theme(); }
        Setting::Large(on)=>{
            if appearance(PAL.theme(),on,false).is_err() { return unchanged() }
            keep("font_size",if on { "large" } else { "standard" });
        }
        Setting::Prose(on)=>{
            let previous=crate::style::PROSE.replace(on);
            if appearance(PAL.theme(),large(),false).is_err() { crate::style::PROSE.set(previous); return unchanged() }
            keep("reading_font",if on { "prose" } else { "mono" });
            refresh_panes();
        }
        Setting::Motion(on)=>if saved().still==on { toggle_motion(); },
        Setting::English(en)=>{
            crate::language::set(en);
            crate::bridge::control(crate::wire::Action::Language(en));
            // 没改过的分工约定、流程和入门技能跟着换语言。
            crate::kit::sync();
            let _=appearance(PAL.theme(),large(),false);
            access(|b|{ b.shelf.english=en; b.save_later(); });
            refresh_panes();
            for h in [screens::frame(),screens::diff_host()] {
                chrome::resize(h);
                unsafe { let _=RedrawWindow(Some(h),None,None,RDW_INVALIDATE|RDW_FRAME|RDW_ALLCHILDREN); }
            }
        }
        Setting::Layout(i)=>screens::choose(i),
        Setting::MainRight(right)=>columns::set_main_right(right),
        Setting::Review(on)=>if on { super::save_review(true); changes::follow(); } else { changes::hide(); },
        Setting::Lock(on)=>if screens::dock::locked()!=on { screens::dock::toggle(); },
        Setting::Single(single)=>screens::set_single(single),
        Setting::ResetSizes=>{ splitter::reset(); screens::dock::reset(); return tr("各栏宽度已还原","Sizes reset").into() }
        Setting::Zone(zone)=>{ set_clock_zone(zone); chrome::redraw(); }
        Setting::MoreZones=>chrome::choose_zone(),
        Setting::Starter(agent)=>{
            let mut list=starters();
            match list.iter().position(|a|*a==agent) {
                Some(_) if list.len()==1=>return tr("至少留一家","Keep at least one").into(),
                Some(i)=>{ list.remove(i); }
                None=>list.push(agent),
            }
            keep("new_project",&list.join(","));
        }
        Setting::OpenAs(None)=>{ access(|b|{ b.shelf.reserved.remove("open_as"); b.save_later(); }); }
        Setting::OpenAs(Some(cli))=>keep("open_as",if cli { "cli" } else { "chat" }),
        Setting::Mates(lead,cli)=>keep(mates_key(lead),if cli { "cli" } else { "chat" }),
        Setting::Flow(flow)=>remember_flow(flow),
        Setting::Access(value)=>remember_permission(value),
        Setting::Steer(on)=>set_redirect(on),
        Setting::Archive(days)=>{
            access(|b|{ b.shelf.archive_days=days; b.save_later(); });
            let n=auto_archive();
            redraw();
            if n>0 { return crate::language::many(n,"已归档 {} 条会话","{} chat archived","{} chats archived").replace("{}",&n.to_string()) }
        }
        Setting::Remind(mode)=>monitor::reminder(mode),
        Setting::Sound(on)=>if saved().silent==on { monitor::sound(); },
        Setting::Editor(editor)=>{
            let kept=access(|b|{
                let old=std::mem::replace(&mut b.shelf.editor,editor);
                let done=b.shelf.save().is_ok();
                if !done { b.shelf.editor=old; }
                done
            });
            if kept!=Some(true) { return tr("无法保存默认编辑器","Could not save default editor").into() }
        }
        Setting::OpenWith=>if open_with::show().is_err() { return tr("无法打开应用设置","Could not open app settings").into() },
        Setting::AddRoot=>{
            let Some(dir)=pick(center::owner(),true) else { return String::new() };
            access(|b|{
                // 重新加上的文件夹，里面移除过的项目也放回来。
                b.shelf.hidden.retain(|id|!projects::under_roots(Path::new(id),std::slice::from_ref(&dir)));
                if !b.shelf.roots.iter().any(|p|key(p)==key(&dir)) { b.shelf.roots.push(dir); }
                b.save_later();
            });
            refresh();
        }
        Setting::Forget(dir)=>{ access(|b|{ b.shelf.roots.retain(|p|key(p)!=key(&dir)); b.save_later(); b.refresh(); }); }
        Setting::Rescan=>{ refresh(); return tr("正在重新找工作树","Looking for worktrees").into() }
        Setting::CopyPath=>{
            let Some(path)=access(|b|projects::real(&b.selected).to_owned()) else { return String::new() };
            return if copy(center::owner(),&path.display().to_string()).is_ok() { format!("{} {}",tr("已复制","Copied"),path.display()) } else { tr("复制失败，请重试","Copy failed. Try again.").into() }
        }
        Setting::Diagnostics=>{
            let recent=access(|b|b.feed.log.iter().find(|r|r.kind.priority()==1).map(|r|r.kind)).flatten();
            let available=[crate::claude_exe::find().is_some(),crate::codex::executable().is_some(),crate::gemini::acp::executable().is_some()];
            let text=diagnostic_summary(unsafe { GetDpiForWindow(screens::frame()) } as f32/96.,crate::bridge::online(),available,recent);
            return if copy(center::owner(),&text).is_ok() { tr("已复制，不含路径和对话内容","Copied, without paths or chat text") } else { tr("复制失败，请重试","Copy failed. Try again.") }.into()
        }
        Setting::Quit=>unsafe { let _=PostMessageW(Some(main_frame()),crate::bridge::QUIT,WPARAM(0),LPARAM(0)); },
    }
    redraw();
    String::new()
}

#[cfg(test)]
pub(in crate::window::workspace) fn add_root(dir:PathBuf) { access(|b|b.shelf.roots.push(dir)); }
