//! 空会话里的示例只填入草稿。正文查找及很矮的窗口仍使用阅读器。
use super::*;

const EXAMPLES:[(&str,&str,&str);3]=[
    ("开始任务","写清目标和希望得到的结果","请帮我完成下面的任务。\r\n\r\n目标：\r\n要求：\r\n希望得到的结果："),
    ("比较方案","按同一组条件比较取舍","请比较下面的方案，说明各自的好处、代价和推荐理由。\r\n\r\n方案一：\r\n方案二："),
    ("检查改动","看影响范围和需要补测的地方","请检查当前项目的改动，列出可能影响使用的问题、触发步骤和建议补测的场景。"),
];

impl App {
    pub(super) fn starter(&self,w:f32,h:f32)->Option<[f32;3]> {
        let incoming=self.chat.draft_origin.is_some() && self.chat.turn==0
            && self.reader.history.questions.is_empty() && !self.chat.asleep();
        if !(self.reader.history.welcome || incoming) || !self.chat.active || self.chat.menu || self.chat.tasks.open()
            || self.files.open() || self.chat.loading || self.chat.busy || self.reader.searching() || self.reader.has_selection()
            || unsafe { GetWindowTextLengthW(self.search.hwnd) }!=0 { return None }
        let room=h-self.composer(h)-FOOT-self.task_bar()-self.file_bar()-HEADER;
        if room<372. || w<402. { return None }
        let inset=(w*0.065).clamp(24.,72.);
        Some([inset,HEADER+((room-338.)*0.29).clamp(16.,172.),(w-2.*inset).min(568.)])
    }

    fn example_rect([x,y,width]:[f32;3],i:usize)->[f32;4] {
        [x,y+70.+i as f32*55.,width,48.]
    }

    pub(super) fn example_at(&self,w:f32,h:f32,x:f32,y:f32)->Option<(usize,[f32;4])> {
        if self.chat.draft_origin.is_some() { return None }
        let bounds=self.starter(w,h)?;
        (0..3).find_map(|i|{
            let box_=Self::example_rect(bounds,i);
            let [l,t,width,height]=box_;
            ((l..l+width).contains(&x) && (t..t+height).contains(&y)).then_some((i,box_))
        })
    }

    fn example(&self,index:usize)->(&'static str,&'static str,&'static str) {
        if crate::language::is_en() {
            return [("Start","Describe the expected result","Please help with this task.\r\n\r\nGoal:\r\nRequirements:\r\nExpected result:"),
                ("Compare","Compare trade-offs","Please compare these options and explain your recommendation.\r\n\r\nOption A:\r\nOption B:"),
                ("Review","Check risks and missing tests","Review the changes and identify risks, reproduction steps and missing tests.")][index]
        }
        if index==2 && self.chat.claude.is_some() && self.chat.temporary {
            ("检查改动","把要检查的改动贴在下方","请检查我贴出的改动，列出可能影响使用的问题和建议补测的场景。\r\n\r\n")
        } else { EXAMPLES[index] }
    }

    pub(super) fn insert_example(&mut self,index:usize) {
        if unsafe { GetWindowTextLengthW(self.draft.hwnd) }==0 {
            self.draft.insert(self.example(index).2);
        } else {
            self.info="已保留原草稿，清空输入框后可填入示例".into();
        }
        self.draft.focus(false);
    }

    pub(super) fn draw_starter(&self,p:&Paint,bounds:[f32;3]) {
        let [x,y,width]=bounds;
        let f=&self.fonts;
        let tone=PAL.muted;
        let mode=if self.chat.temporary { crate::language::tr("临时对话 · 不保存历史","Temporary chat · No history").to_string() }
            else { self.chat.agent().to_owned() };
        p.round(x,y+5.,7.,7.,3.5,tone);
        p.label(x+16.,y-1.,width-16.,&mode,&f.small,PAL.muted);
        if let Some(origin)=&self.chat.draft_origin {
            p.label(x,y+26.,width,&origin.title,&f.title,PAL.text);
            p.label(x,y+62.,width,crate::language::tr("草稿未发送","Unsent draft"),&f.small,PAL.muted);
            p.round(x,y+94.,width,160.,9.,PAL.surface);
            p.round(x,y+110.,3.,128.,1.5,tone);
            p.label(x+19.,y+105.,width-38.,crate::language::tr("交接原文摘录","Excerpt"),&f.small,tone);
            for (i,line) in origin.excerpt.lines().enumerate() {
                p.label(x+19.,y+134.+i as f32*27.,width-38.,line,&f.project,PAL.text);
            }
        } else {
            p.label(x,y+26.,width,crate::language::tr("这次想做什么？","What would you like to do?"),&f.title,PAL.text);
            for i in 0..EXAMPLES.len() {
                let (title,_,_)=self.example(i);
                let [l,top,w,h]=Self::example_rect(bounds,i);
                p.round(l,top,w,h,7.,PAL.surface);
                p.label(l+17.,top+13.,76.,title,&f.project,PAL.text);
                p.chevron(l+w-23.,top+24.,0.,tone);
            }
        }
        p.label(x,y+246.,width,crate::language::tr("工作目录","Folder"),&f.small,PAL.muted);
        p.paragraph(rect(x,y+268.,width,41.),&self.directory.display().to_string(),&f.small,PAL.text);
    }
}
