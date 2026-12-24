//! 画面恢复。内存或显存耗尽、桌面合成器重启之后，绘图设备会作废，窗口停在旧画面，看起来就是卡死。
//! 这里换一套新设备并重建全部窗口的画面，会话、草稿和滚动位置原样保留。
use super::*;
use std::time::Duration;

/// 健康检查发给主窗口：0 重建画面，1 显示内存提醒。
pub(in crate::window) const REVIVE:u32=WM_APP+195;
pub(super) const RETRY:usize=83;

#[derive(Clone,Copy,Default)]
struct State { waiting:bool,tries:usize,last:Option<Instant> }
thread_local! { static STATE:Cell<State>=const { Cell::new(State { waiting:false,tries:0,last:None }) }; }

/// 画面没画出来时调用。连续失败会逐次拉长间隔，避免反复重建占满处理器。
pub(in crate::window) fn request() {
    let frame=screens::frame();
    let mut s=STATE.get();
    if frame.is_invalid() || s.waiting { return }
    if s.last.is_some_and(|t|t.elapsed()>Duration::from_secs(60)) { s.tries=0; }
    s.waiting=unsafe { SetTimer(Some(frame),RETRY,[10,1000,2000,5000,10000][s.tries.min(4)],None) }!=0;
    STATE.set(s);
}

/// 回到窗口时顺手检查设备，睡眠或锁屏期间丢失的画面一回来就能恢复。
pub(super) fn check() {
    if DESKS.with_borrow(|ds|ds.first().is_some_and(|d|d.apps[0].try_borrow().is_ok_and(|a|a.gfx.lost()))) { request(); }
}

pub(super) fn tick() {
    unsafe { let _=KillTimer(Some(screens::frame()),RETRY); }
    let s=STATE.get();
    STATE.set(State { waiting:false,tries:s.tries+1,last:Some(Instant::now()) });
    match rebuild() {
        Ok(())=>crate::fault::note("画面已重建"),
        Err(e)=>{ crate::fault::note(&format!("画面重建失败 · {e}")); request(); }
    }
}

pub(super) fn rebuild()->Result<()> {
    let busy=||windows::core::Error::from(ERROR_BUSY);
    let desks=DESKS.with_borrow(Clone::clone);
    if desks.iter().any(|d|d.apps.iter().any(|a|a.try_borrow_mut().is_err())) || sidebar::main_frame().is_invalid() { return Err(busy()) }
    // 先确认新设备能建出来，内存仍然不够时旧画面保持不动。
    let gfx=App::device()?;
    // 文字布局缓存认字体对象，换一份字体就会连同旧设备的着色一起作废。
    let fonts=Rc::new(Fonts::from_metrics(crate::style::SIZE.get())?);
    screens::revive(&gfx)?;
    for app in desks.iter().flat_map(|d|&d.apps) { app.borrow_mut().revive(&gfx,&fonts)?; }
    sidebar::revive(&gfx,&fonts)?;
    changes::revive(&gfx,&fonts)?;
    center::revive(&gfx,&fonts)?;
    screens::repaint();
    Ok(())
}

/// 窗口过程里出了 panic。画面可能只画到一半，重建后继续用；十秒内反复出错则保存现场并重开。
pub(in crate::window) fn broken() {
    restore::changed();
    request();
    if crate::fault::storm()<12 { return }
    crate::fault::note("界面反复出错，保存现场后重开");
    let _=crate::fault::caught(restore::save);
    if let Ok(exe)=std::env::current_exe() { let _=std::process::Command::new(exe).spawn(); }
    std::process::exit(1);
}

#[test]
fn lost_device_is_replaced_without_losing_drafts_or_reading_position() {
    let (frame,[left,right])=build().unwrap();
    let _window=super::tests::TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    left.inspect(|a|{
        a.switch(false);
        a.reader=Reader::new(History::demo(15));
        a.reader.jump(10);
        a.draft.replace("还没发的草稿");
    });
    left.draw();
    right.draw();
    let anchor=left.inspect(|a|a.reader.top_glyph());
    let old=left.inspect(|a|Rc::as_ptr(&a.gfx));
    // 连续两次都要成功：旧的合成目标没放干净时，第二次会报窗口已被占用。
    for _ in 0..2 { rebuild().unwrap(); }
    for pane in [left,right] {
        pane.draw();
        pane.inspect(|a|{ assert_ne!(Rc::as_ptr(&a.gfx),old); assert!(!a.gfx.lost()); });
    }
    left.inspect(|a|{
        assert_eq!(a.draft.text(),"还没发的草稿");
        assert_eq!(a.reader.top_glyph().0,anchor.0);
    });
    // 正在处理别的消息时不强行重建，交给下一次重试。
    left.inspect(|_|assert!(rebuild().is_err()));
    right.draw();
}
