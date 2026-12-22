//! 拖标签：在标签行里换位置，拖到左侧或右侧分成两栏，拖到另一栏就搬过去。
use super::*;

/// 松手会放到哪里。
#[derive(Clone,Copy,Debug,PartialEq)]
enum Zone { Place(usize), Side(bool), Column, Narrow }

struct Drag {
    from:HWND,
    key:u64,
    label:String,
    at:(f32,f32),
    live:bool,
    over:Option<(HWND,Zone)>,
    /// 光标所在的那一栏和栏内位置，旁边画出正在拖的标签。
    cursor:Option<(HWND,f32,f32)>,
}

thread_local! { static DRAG:RefCell<Option<Drag>>=const { RefCell::new(None) }; }

fn point(hwnd:HWND,lp:LPARAM)->(f32,f32) {
    let scale=unsafe { GetDpiForWindow(hwnd) }.max(1) as f32/96.;
    (lp.0 as i16 as f32/scale,(lp.0>>16) as i16 as f32/scale)
}

fn repaint() {
    if let Some(pair)=panes::visible() { for p in pair { unsafe { let _=InvalidateRect(Some(p.hwnd),None,false); } } }
}

pub(super) fn cancel()->bool {
    let Some(drag)=DRAG.with_borrow_mut(Option::take) else { return false };
    if !drag.live { return false }
    unsafe { if GetCapture()==drag.from { let _=ReleaseCapture(); } }
    repaint();
    true
}

/// 光标在哪一栏，松手会怎样。
fn aim(from:HWND,key:u64,lp:LPARAM)->(Option<(HWND,Zone)>,Option<(HWND,f32,f32)>) {
    let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    unsafe { let _=ClientToScreen(from,&mut pt); }
    let Some(pair)=panes::visible() else { return (None,None) };
    let hit=pair.into_iter().find(|p|{
        let mut r=RECT::default();
        !screens::hidden(p.hwnd) && unsafe { GetWindowRect(p.hwnd,&mut r) }.is_ok() && (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y)
    });
    let Some(pane)=hit else { return (None,None) };
    unsafe { let _=ScreenToClient(pane.hwnd,&mut pt); }
    let found=with_app(pane.hwnd,|a|{
        let (x,y,w)=(pt.x as f32/a.scale,pt.y as f32/a.scale,a.size.0 as f32/a.scale);
        let zone=if pane.hwnd!=from { Some(Zone::Column) }
            else if y<tabs::TOP {
                let l=a.header_layout(w);
                l.visible().find(|&i|{ let [l,_,w,_]=l.tab(i); (l..l+w).contains(&x) }).filter(|&i|a.slot(i).key!=key).map(Zone::Place)
            }
            else if !screens::single() { None }
            else if !(w/3. ..w*2./3.).contains(&x) { Some(if screens::roomy() { Zone::Side(x>w*0.5) } else { Zone::Narrow }) }
            else { None };
        (zone,x,y)
    });
    let Some((zone,x,y))=found else { return (None,None) };
    (zone.map(|z|(pane.hwnd,z)),Some((pane.hwnd,x,y)))
}

/// 标签上按下、移动、松开。拖起来以后其余处理都不再收到这些消息。
pub(in crate::window) fn event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->bool {
    match msg {
        WM_LBUTTONDOWN=>{
            let (x,y)=point(hwnd,lp);
            let tab=with_app(hwnd,|a|match a.header_hit(a.size.0 as f32/a.scale,x,y) {
                Some(tabs::Hit::Tab(i)) if a.chat.active && !a.slot(i).relay.background()=>Some((a.slot(i).key,a.tab_text(a.slot(i),180.))),
                _=>None,
            }).flatten();
            DRAG.set(tab.map(|(key,label)|Drag { from:hwnd,key,label,at:(x,y),live:false,over:None,cursor:None }));
            false
        }
        WM_MOUSEMOVE=>{
            let Some((from,key,at,live))=DRAG.with_borrow(|d|d.as_ref().map(|d|(d.from,d.key,d.at,d.live))) else { return false };
            if from!=hwnd { return false }
            if wp.0&1==0 { DRAG.set(None); if live { repaint(); } return live }
            let (x,y)=point(hwnd,lp);
            if !live {
                if (x-at.0).abs().max((y-at.1).abs())<8. { return false }
                unsafe { SetCapture(hwnd); if GetCapture()!=hwnd { DRAG.set(None); return false } }
            }
            let (over,cursor)=aim(hwnd,key,lp);
            DRAG.with_borrow_mut(|d|if let Some(d)=d { (d.live,d.over,d.cursor)=(true,over,cursor); });
            repaint();
            true
        }
        WM_LBUTTONUP=>{
            let Some(drag)=DRAG.with_borrow_mut(|d|d.take_if(|d|d.from==hwnd)) else { return false };
            if !drag.live { return false }
            let (over,_)=aim(hwnd,drag.key,lp);
            unsafe { let _=ReleaseCapture(); }
            repaint();
            match over {
                Some((_,Zone::Place(i)))=>columns::reorder(hwnd,drag.key,i),
                Some((_,Zone::Side(right)))=>columns::drop_tab(hwnd,drag.key,right),
                Some((pane,Zone::Column))=>if let Some((_,side))=owner(pane) { columns::drop_tab(hwnd,drag.key,columns::right(side)); },
                Some((_,Zone::Narrow))=>columns::drop_tab(hwnd,drag.key,true),
                None=>{}
            }
            true
        }
        WM_CAPTURECHANGED|WM_CANCELMODE=>cancel(),
        _=>false,
    }
}

/// 画出松手后的位置和跟着光标走的标签。
pub(in crate::window) fn draw(p:&Paint,a:&App,w:f32,h:f32) {
    use crate::language::tr;
    DRAG.with_borrow(|d|{
        let Some(d)=d.as_ref().filter(|d|d.live) else { return };
        let team=columns::lead().is_some();
        if let Some((_,zone))=d.over.filter(|o|o.0==a.hwnd) {
            let top=a.header_height();
            let area=match zone {
                Zone::Side(right)=>Some(([if right { w*0.5 } else { 0. },top,w*0.5,h-top],match (team,right) {
                    (true,true)=>tr("主对话放右边","Lead on the right"),(true,false)=>tr("主对话放左边","Lead on the left"),
                    (_,true)=>tr("放到右边","Open on the right"),_=>tr("放到左边","Open on the left"),
                })),
                Zone::Column=>Some(([0.,top,w,h-top],if team { tr("主对话换到这边","Move the lead here") } else { tr("移到这一栏","Move to this column") })),
                Zone::Narrow=>Some(([0.,top,w,h-top],tr("窗口太窄，放不下两栏","The window is too narrow for two columns"))),
                Zone::Place(i)=>{
                    let [x,y,width,height]=a.header_layout(w).tab(i);
                    p.veil(x,y+1.,width,height-1.,4.,PAL.accent,0.22);
                    None
                }
            };
            if let Some(([x,y,width,height],text))=area {
                let tone=if zone==Zone::Narrow { PAL.gold } else { PAL.accent };
                p.veil(x,y,width,height,0.,tone,0.10);
                for [x,y,w,h] in [[x,y,width,2.],[x,y+height-2.,width,2.],[x,y,2.,height],[x+width-2.,y,2.,height]] { p.fill(x,y,w,h,tone); }
                let span=(mono_width(text,p.fonts.metrics.action)+36.).min(width-16.);
                p.bubble(x+(width-span)*0.5,y+height*0.5-19.,span,38.,6.);
                p.paragraph(rect(x+(width-span)*0.5,y+height*0.5-19.,span,38.),text,&p.fonts.action,PAL.text);
            }
        }
        if let Some((_,x,y))=d.cursor.filter(|c|c.0==a.hwnd) {
            let span=(mono_width(&d.label,p.fonts.metrics.project)+28.).min(240.);
            let (x,y)=((x+12.).min(w-span-4.).max(4.),(y+14.).min(h-34.));
            p.bubble(x,y,span,30.,5.);
            p.line(x+12.,y+3.,span-22.,&d.label,&p.fonts.single,PAL.text);
        }
    });
}
