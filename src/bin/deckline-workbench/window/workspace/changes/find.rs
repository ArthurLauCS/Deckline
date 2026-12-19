use super::*;
use crate::language::tr;

impl Panel {
    pub(super) fn step_file(&mut self,back:bool) {
        let tree:Vec<_>=if self.tree_visible() {
            self.tree.iter().enumerate().filter_map(|(row,item)|item.file.map(|file|(row,file))).collect()
        } else { Vec::new() };
        let count=self.visible_files();
        if count==0 { return }
        let current=if self.tree_visible() { tree.iter().position(|&(_,file)|file==self.index) }
            else { self.filtered.as_ref().map_or(Some(self.index),|files|files.iter().position(|&i|i==self.index)) };
        let pos=match (current,back) {
            (Some(n),true)=>(n+count-1)%count,
            (Some(n),false)=>(n+1)%count,
            (None,true)=>count-1,
            (None,false)=>0,
        };
        let (row,index)=if self.tree_visible() { tree[pos] } else { (pos,self.filtered.as_ref().map_or(pos,|ids|ids[pos])) };
        if index!=self.index { self.choose(index); }
        self.first=row.saturating_sub(1);
        self.hint=format!("{} / {count}",pos+1);
    }

    pub(super) fn visible_files(&self)->usize {
        if self.tree_visible() { self.tree.iter().filter(|r|r.file.is_some()).count() }
        else { self.filtered.as_ref().map_or(self.files.len(),Vec::len) }
    }

    pub(super) fn update_filter(&mut self) {
        self.filtered=self.find_files.then(||{
            let q=self.query.text().to_lowercase();
            self.files.iter().enumerate().filter_map(|(i,f)|f.path.to_lowercase().contains(&q).then_some(i)).collect()
        });
        self.first=0;
    }

    pub(super) fn find(&mut self,step:isize) {
        let q=self.query.text().to_lowercase();
        if self.find_files {
            self.update_filter();
            if step!=0 { self.step_file(step<0); return }
        }
        if q.is_empty() { self.hint.clear(); self.match_row=None; return }
        let mut hits=Vec::new();
        if let Some(indices)=&self.filtered { hits.extend_from_slice(indices); }
        else {
            hits.extend(self.lines.iter().enumerate().filter_map(|(i,line)|line.text.to_lowercase().contains(&q).then_some(i)));
        }
        let current=if self.find_files { Some(self.index) } else { self.match_row };
        let n=hits.len();
        if n==0 {
            self.match_row=None;
            self.hint=tr("没有匹配项","No matches").into();
            return
        }
        let pos=current.and_then(|v|hits.iter().position(|&i|i==v)).map_or(if step<0 { n-1 } else { 0 },|p|(p as isize+step).rem_euclid(n as isize) as usize);
        let i=hits[pos];
        if self.find_files {
            self.first=pos.saturating_sub(1);
        } else {
            self.match_row=Some(i);
            self.top=self.visual(i).saturating_sub(2);
            let text=self.lines[i].text.to_lowercase();
            self.column=text.find(&q).map(|at|data::display_width(&text[..at]).saturating_sub(5)).unwrap_or(0).min(self.max_column());
        }
        self.hint=format!("{} / {n}",pos+1);
    }

    pub(super) fn query_key(&mut self,key:usize,shift:bool) {
        if key==27 {
            self.find_files=false;
            self.find_open=false;
            self.filtered=None;
            self.match_row=None;
            self.query.hide();
            self.hint.clear();
            unsafe { let _=SetFocus(Some(self.hwnd)); }
        } else { self.find(if shift { -1 } else { 1 }); }
        unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
    }
}

pub(super) fn open(files:bool) {
    access(|m|{
        m.find_open=true;
        m.find_files=files;
        m.match_row=None;
        m.update_filter();
        m.hint=if files { tr("输入文件名，回车切换","Filter files · Enter to switch") }
            else { tr("输入内容，回车查找下一处","Find in diff · Enter for next") }.into();
        let _=m.draw();
        m.query.focus(true);
    });
}
