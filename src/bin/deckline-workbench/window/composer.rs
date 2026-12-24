use super::*;
use tabs::Area;

#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Input { Main, Attach, Skills, Extras, Stop, Swap, Answer, Previous, Cancel }

pub(super) struct Layout {
    pub width:f32,
    buttons:[Option<(Input,Area)>;4],
}

impl Layout {
    #[cfg(test)]
    pub(super) fn check_right(&self,w:f32) {
        for (_,[_x,y,..]) in self.buttons() {
            let right=self.buttons().filter(|(_,r)|r[1]==y).map(|(_,r)|r[0]+r[2]).fold(0.,f32::max);
            assert!((right-(w-16.)).abs()<0.01);
        }
    }
    pub fn buttons(&self)->impl Iterator<Item=(Input,Area)>+'_ { self.buttons.iter().flatten().copied() }
    pub fn hit(&self,x:f32,y:f32)->Option<(Input,Area)> { self.buttons().find(|&(_,r)|tabs::inside(r,x,y)) }
}

impl App {
    pub(super) fn input_layout(&self,w:f32,y:f32)->Layout {
        use Input::*;
        let c=&self.chat;
        let mut buttons=[None;4];
        let m=self.fonts.metrics;
        let mut row=|slot:usize,top:f32,width:f32,items:[Option<Input>;3]| {
            let count=items.iter().flatten().count();
            if count==0 { return }
            let cell=(width+m.gap)/count as f32;
            for (i,item) in items.into_iter().flatten().enumerate() {
                buttons[slot+i]=Some((item,[w-m.margin-width+i as f32*cell,y+top,cell-m.gap,m.control]));
            }
        };
        if c.tasks.answering() {
            let width=tasks::action_width(w)-m.margin;
            row(0,8.,width,[Some(Answer),None,None]);
            row(1,46.,width,[c.tasks.previous().then_some(Previous),(!c.tasks.relay_edit()).then_some(Cancel),None]);
            return Layout { width:tasks::action_width(w),buttons }
        }
        let wide=c.active && !c.menu && w-self.input_left(w)>=530.;
        // 等宽字体下英文按钮更宽，大字号时一并放宽。
        let width=if wide { 154. } else { 96. }+if m.body>METRICS.body { 12. } else { 0. };
        // 输入框随多行增高时按钮贴底；协作中没有主按钮时，附件行顶上来，不在上排留空。
        let grow=self.composer_growth();
        // 协作期间输入框和主按钮保持可用，按三态发送。
        let main=true;
        if !c.menu {
            // 群聊里停的是整场讨论，用上面的「到此为止」。
            let extra=if self.speaking() { None } else if c.active && c.busy { Some(Stop) } else if c.can_swap() { Some(Swap) } else { None };
            row(1,if main { 49. } else { 9. }+grow,width,[Some(if !c.active || wide { Attach } else { Extras }),wide.then_some(Skills),extra]);
        }
        if main {
            buttons[0]=Some((Main,[w-width-m.margin,y+9.+grow,width,m.control+m.gap]));
        }
        Layout { width,buttons }
    }

    /// 输入框超过默认高度的部分。按钮整体下移这么多，与输入框底边对齐。
    fn composer_growth(&self)->f32 {
        if !self.adjustable() { return 0. }
        let h=self.size.1 as f32/self.scale;
        (self.composer(h)-workspace::splitter::height(self.side,h)).max(0.)
    }

    pub(super) fn draw_input(&self,p:&Paint,layout:&Layout) {
        use Input::*;
        use crate::language::tr;
        let c=&self.chat;
        let f=p.fonts;
        // 并排两栏时，只有正在用的那一栏把主按钮涂成强调色，一眼看出打的字会发到哪边。
        let here=!workspace::splitter::paired() || workspace::panes::side()==self.side;
        for (hit,[x,y,w,h]) in layout.buttons() {
            let label=match hit {
                Attach=>tr("附件","Files"),Skills=>tr("技能","Skills"),Extras=>"＋",Stop=>tr("停止","Stop"),Swap=>tr("换草稿","Swap"),
                Main if c.menu=>tr("返回对话","Back"),
                Main if self.commands_visible() && !self.commands.more=>tr("选中指令","Select"),
                Main if !c.active=>if self.replay.is_some() { tr("停止回放","Stop") } else { tr("本地试发","Preview") },
                Main if c.stopping=>tr("停止中…","Stopping…"),
                Main if c.tasks.pending().is_some()=>tr("查看待办","Review"),
                Main if c.queued()=>tr("撤回排队","Unqueue"),
                Main if c.steering()=>tr("追加中…","Sending…"),
                Main if self.compose_on()=>self.plan_label(layout.width>=150.),
                Main if c.busy && c.redirect()=>if c.native_steer() { if layout.width>=150. { tr("运行中追加","Steer") } else { tr("追加","Steer") } } else { tr("中断并改发","Interrupt") },
                Main if c.busy=>tr("排队发送","Queue"),
                Main=>tr("发送","Send"),
                _=>continue,
            };
            let (bg,fg)=if hit==Stop || hit==Main && !c.active && self.replay.is_some() { (PAL.minus,PAL.neg) }
                else if hit!=Main || c.menu || c.queued() && c.tasks.pending().is_none() { (PAL.surface,PAL.text) }
                else if c.stopping || c.steering() || self.compose_on() && matches!(self.plan(),super::steer::Plan::Blocked(_)) { (PAL.surface,PAL.muted) } else if !here { (PAL.surface,PAL.text) } else { (PAL.accent,PAL.panel) };
            let bg=if hit==Main && self.motion.hovered()==Some([x,y,w,h]) { blend(bg,if PAL.light { PAL.shade } else { PAL.text },0.16) } else { bg };
            p.round(x,y,w,h,6.,bg);
            p.paragraph(rect(x,y,w,h),label,if hit==Main { &f.action } else { &f.caption },fg);
        }
    }
}

#[test]
fn input_and_header_hits_match_visible_controls() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    for w in [446.,529.,530.,620.,1024.] {
        for busy in [false,true] {
            a.chat.busy=busy;
            let h=760.;
            let top=h-FOOT-a.composer(h);
            let layout=a.input_layout(w,top);
            layout.check_right(w);
            for (key,area @ [x,y,width,height]) in layout.buttons() {
                let (cx,cy)=(x+width/2.,y+height/2.);
                assert_eq!(layout.hit(cx,cy),Some((key,area)));
                assert_eq!(a.control_at(w,h,cx,cy),Some(area));
                assert_eq!(layout.buttons().filter(|&(_,r)|tabs::inside(r,cx,cy)).count(),1);
            }
            assert_eq!(layout.buttons().any(|(k,_)|k==Input::Stop),busy);
            assert_eq!(layout.buttons().any(|(k,_)|k==Input::Extras),w-a.input_left(w)<530.);
            let l=a.header_layout(w);
            use tabs::Hit::*;
            for key in [Add,View,Solo,Team,Search,More] {
                let area @ [x,y,width,height]=l.area(key);
                let (cx,cy)=(x+width/2.,y+height/2.);
                assert_eq!(a.header_hit(w,cx,cy),Some(key));
                assert_eq!(a.control_at(w,h,cx,cy),Some(area));
            }
        }
    }
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
