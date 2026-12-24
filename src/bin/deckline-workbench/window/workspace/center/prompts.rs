//! 「提示词」：工作台随团队会话发给队长的每一份文字，点开就能看全文，改过的和自带的分得清。
use super::*;
use super::settings::{Sheet,button};
use crate::{kit::{Help,Piece,State},language::tr};

impl Page {
    /// 这一页要从文件里读的都在这里读好。换页、点过、窗口回到前面时读，开着时最多一秒一次，不跟着每次重画去读。
    pub(super) fn reread(&mut self) {
        self.read=Some(std::time::Instant::now());
        if matches!(self.tab,Tab::Start|Tab::Roles) { (self.crew,self.lineup)=(crate::members::troubles(),crate::members::lineup()); }
        if self.tab==Tab::Start { for (i,name) in crate::roles::AGENTS.iter().enumerate() { (self.out[i],self.left[i])=(sidebar::signed_out(i),sidebar::quota_summary(name)); } }
        if matches!(self.tab,Tab::Start|Tab::Prompts) { self.pieces=Piece::all().map(|p|(p,p.state())).collect(); }
        if self.tab==Tab::Prompts { self.guide=if self.whole { crate::ask::shown(self.flow.unwrap_or_else(sidebar::last_flow),self.lead,self.cli) } else { String::new() }; }
        if self.tab==Tab::Context { self.used=std::array::from_fn(|i|context::usage(i,&self.dir,&self.home,&self.all,&self.reports)); }
    }
    /// 开着的时候，读好的东西放久了再读一遍。
    pub(super) fn freshen(&mut self) { if self.read.is_none_or(|t|t.elapsed().as_millis()>=1000) { self.reread(); } }
    pub(super) fn state(&self,piece:Piece)->State { self.pieces.iter().find(|p|p.0==piece).map_or(State::Factory,|p|p.1) }

    pub(super) fn draw_prompts(&self,s:&mut Sheet) {
        s.group(tr("团队规矩和流程","Team rules and flows"));
        for piece in Piece::all().filter(|p|!matches!(p,Piece::Skill(_))) { self.draw_piece(s,piece); }
        s.group(tr("团队入门技能","Starter team skills"));
        for piece in Piece::skills() { self.draw_piece(s,piece); }
        s.group(tr("实际发给队长的","What the lead receives"));
        let flow=self.flow.unwrap_or_else(sidebar::last_flow);
        let shown=self.whole;
        s.item(None,tr("全文","Full text"),&format!("{} · {} · {}",self.lead,if self.cli { "CLI" } else { tr("聊天","Chat") },flow.label()),PAL.muted,Some((shown,Act::Whole)),vec![]);
        if shown { s.text(&self.guide); }
        s.y+=8.;
        let mut all=vec![button(Help::Flow.label(),Act::Ask(Help::Flow))];
        if let Some(dir)=crate::profile::folder().filter(|d|d.is_dir()) { all.push(button(tr("打开文件夹","Open folder"),Act::Folder(dir))); }
        s.buttons(all);
    }

    fn draw_piece(&self,s:&mut Sheet,piece:Piece) {
        let edit=||button(tr("编辑","Edit"),Act::Edit(piece));
        let armed=self.armed==Some(Act::Restore(piece));
        let (note,ink,buttons)=match self.state(piece) {
            State::Factory=>(tr("自带","Built in"),PAL.muted,vec![edit()]),
            State::Edited=>(tr("你改过","Edited"),PAL.accent,vec![edit(),button(if armed { tr("确认换回","Confirm") } else { tr("换回自带","Restore") },Act::Restore(piece))]),
            State::Newer=>(tr("你改过，自带的有新版","Edited. A new built-in version is out"),PAL.gold,vec![edit(),button(if armed { tr("确认换成新版","Confirm") } else { tr("用新版","Use new") },Act::Restore(piece)),button(tr("留着我的","Keep mine"),Act::Keep(piece))]),
            State::Unreadable=>(tr("太长或读不出来，先用自带的","Too long or unreadable. Using the built-in one"),PAL.gold,vec![edit(),button(if armed { tr("确认换回","Confirm") } else { tr("换回自带","Restore") },Act::Restore(piece))]),
            State::Absent=>(tr("还没放进来","Not added"),PAL.muted,vec![button(tr("放进来","Add"),Act::Starter)]),
        };
        let open=self.opened==Some(piece);
        s.item(None,piece.name(),note,ink,Some((open,Act::Open(piece))),buttons);
        if open { s.text(&piece.text()); }
    }
}
