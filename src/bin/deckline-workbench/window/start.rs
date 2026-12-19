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
        let room=h-self.composer(h)-FOOT-self.task_bar()-self.file_bar()-self.header_height();
        // 矮窗或窄窗改用紧凑排版：不画大标题和说明，三张卡片收成单行，仍可点选。
        let (compact,need)=starter_mode(w,room)?;
        self.starter_compact.set(compact);
        let inset=if compact { 16. } else { (w*0.065).clamp(24.,72.) };
        let top=if compact { 8. } else { ((room-need)*0.29).clamp(16.,172.) };
        Some([inset,self.header_height()+top,(w-2.*inset).min(568.)])
    }

    fn example_rect(&self,[x,y,width]:[f32;3],i:usize)->[f32;4] {
        if self.starter_compact.get() { [x,y+28.+i as f32*42.,width,36.] } else { [x,y+70.+i as f32*62.,width,54.] }
    }

    pub(super) fn example_at(&self,w:f32,h:f32,x:f32,y:f32)->Option<(usize,[f32;4])> {
        if self.chat.draft_origin.is_some() { return None }
        let bounds=self.starter(w,h)?;
        (0..3).find_map(|i|{
            let box_=self.example_rect(bounds,i);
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
            self.info=crate::language::tr("已保留原草稿，清空输入框后可填入示例","Draft kept · clear the box to use an example").into();
        }
        self.draft.focus(false);
    }

    pub(super) fn draw_starter(&self,p:&Paint,bounds:[f32;3]) {
        let [x,y,width]=bounds;
        let f=&self.fonts;
        let compact=self.starter_compact.get();
        let mode=if self.chat.temporary { crate::language::tr("临时对话 · 不保存历史","Temporary chat · No history").to_string() }
            else { self.chat.agent().to_owned() };
        // 状态点用当前助手的品牌色。
        p.round(x,y+7.,7.,7.,3.5,self.chat.provider().tone());
        p.line(x+16.,y,width-16.,&mode,&f.single,PAL.muted);
        let bottom=if let Some(origin)=&self.chat.draft_origin {
            let title_y=if compact { y+24. } else { y+26. };
            p.line(x,title_y,width,&origin.title,if compact { &f.single_bold } else { &f.single_body },PAL.text);
            let card=if compact { y+54. } else { y+94. };
            let (rows,height)=excerpt_rows(compact);
            p.round(x,card,width,height,9.,PAL.frame);
            p.round(x+1.,card+1.,width-2.,height-2.,8.,PAL.surface);
            p.round(x+12.,card+14.,3.,height-28.,1.5,self.chat.provider().tone());
            p.line(x+24.,card+8.,width-38.,&format!("{} · {}",crate::language::tr("草稿未发送","Unsent draft"),crate::language::tr("交接原文摘录","Excerpt")),&f.single,PAL.muted);
            // 摘录按行数截断，最后一行补省略号，绝不压到下方的工作目录。
            let lines=origin.excerpt.lines().collect::<Vec<_>>();
            for (i,line) in lines.iter().take(rows).enumerate() {
                let more=i+1==rows && lines.len()>rows;
                let text=if more { format!("{line} …") } else { (*line).to_owned() };
                p.line(x+24.,card+34.+i as f32*26.,width-38.,&text,&f.single_body,PAL.text);
            }
            card+height
        } else {
            if !compact { p.line(x,y+26.,width,crate::language::tr("这次想做什么？","What would you like to do?"),&f.single_body,PAL.text); }
            for i in 0..EXAMPLES.len() {
                let (title,detail,_)=self.example(i);
                let [l,top,w,h]=self.example_rect(bounds,i);
                let hot=self.motion.hovered()==Some([l,top,w,h]);
                p.round(l,top,w,h,7.,if hot { PAL.accent_line } else { PAL.frame });
                p.round(l+1.,top+1.,w-2.,h-2.,6.,PAL.surface);
                if compact {
                    let span=mono_width(title,f.metrics.project).ceil()+8.;
                    p.line(l+14.,top+(h-23.)/2.,span,title,&f.single_bold,PAL.text);
                    if w-span-60.>=60. { p.line(l+20.+span,top+(h-23.)/2.,w-span-56.,detail,&f.single,PAL.muted); }
                } else {
                    p.line(l+17.,top+6.,w-60.,title,&f.single_bold,PAL.text);
                    p.line(l+17.,top+28.,w-60.,detail,&f.single,PAL.muted);
                }
                p.chevron(l+w-23.,top+h/2.,0.,PAL.muted);
            }
            let [_,top,_,h]=self.example_rect(bounds,2);
            top+h
        };
        let folder=self.directory.display().to_string();
        if compact {
            p.line(x,bottom+8.,width,&format!("{} · {folder}",crate::language::tr("工作目录","Folder")),&f.single,PAL.muted);
        } else {
            p.line(x,bottom+10.,width,crate::language::tr("工作目录","Folder"),&f.single,PAL.muted);
            p.paragraph(rect(x,bottom+32.,width,41.),&folder,&f.small,PAL.text);
        }
    }
}

/// 摘录卡片的最多行数与高度。
fn excerpt_rows(compact:bool)->(usize,f32) { if compact { (2,92.) } else { (4,144.) } }

/// 能放下完整启动页时用标准排版，矮窗或窄窗用紧凑排版，再小才交还阅读器。返回是否紧凑和所需高度。
pub(super) fn starter_mode(w:f32,room:f32)->Option<(bool,f32)> {
    if room>=372. && w>=402. { Some((false,338.)) }
    else if room>=196. && w>=280. { Some((true,186.)) }
    else { None }
}

#[test]
fn starter_falls_back_to_a_compact_layout_before_disappearing() {
    assert_eq!(starter_mode(720.,500.),Some((false,338.)));
    assert_eq!(starter_mode(380.,500.),Some((true,186.)));
    assert_eq!(starter_mode(720.,240.),Some((true,186.)));
    assert_eq!(starter_mode(720.,120.),None);
    // 标准排版：卡片、工作目录两行都在 338 内；紧凑排版：三张单行卡片加一行目录在 186 内。
    let (_,excerpt)=excerpt_rows(false);
    assert!(70.+2.*62.+54.+10.+32.+41.<=338. && 94.+excerpt+10.+32.+41.<=338.);
    let (_,excerpt)=excerpt_rows(true);
    assert!(28.+2.*42.+36.+8.+23.<=186. && 54.+excerpt+8.+23.<=186.);
}
