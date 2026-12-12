//! 视口锚定在首行和行内偏移。只有经过视口的行才调用 DirectWrite，翻页不遍历历史。
use crate::{history::{History, Kind, Row}, style::*};
use crate::history::operation::{Operation,State};
use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::{Direct2D::*, DirectWrite::*};
use windows::core::{BOOL, Result};

type Position = (usize, u32);

struct Search {
    query: String,
    next: usize,
    remaining: usize,
    reverse: bool,
    skip: Option<usize>,
}

struct Cell {
    layout: IDWriteTextLayout,
    start: u32,
    len: u32,
}

struct Line {
    number: Option<IDWriteTextLayout>,
    gutter: f32,
    cells: Vec<Cell>,
    height: f32,
    pad: f32,
}

impl Line {
    // 取实际换行后的字形纵坐标，表格各列的行高可能不同。
    fn glyph_center(&self, pos: u32) -> f32 {
        let cell = self.cells.iter().rev().find(|c| pos >= c.start).unwrap_or(&self.cells[0]);
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut x,mut y) = (0.,0.);
        let col = (pos-cell.start).min(cell.len.saturating_sub(1));
        if unsafe { cell.layout.HitTestTextPosition(col,false,&mut x,&mut y,&mut hit) }.is_err() { return self.height/2. }
        self.pad + hit.top + hit.height/2.
    }

    fn new(kind: Kind, text: &str, fonts: &Fonts, width: f32, number: Option<u32>) -> Result<Self> {
        use Kind::*;
        let (format, pad) = match kind {
            Code | Add | Remove | Output => (&fonts.mono, 1.),
            Label => (&fonts.small, 4.),
            Heading => (&fonts.title, 6.),
            Progress | Answer | Tool => (&fonts.bold, 7.),
            User | Choice(..) => (&fonts.body, 6.),
            Table => (&fonts.body, 5.),
            Text => (&fonts.body, 3.),
        };
        let gutter = if number.is_some() { 54. } else { 0. };
        let number = number.map(|n| unsafe {
            let text=n.to_string().encode_utf16().collect::<Vec<_>>();
            let layout=fonts.dw.CreateTextLayout(&text,&fonts.small,gutter-7.,23.)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok::<_,windows::core::Error>(layout)
        }).transpose()?;
        let mut cells = Vec::new();
        let columns = if kind == Table { text.matches('|').count() + 1 } else { 1 };
        let mut height = 21_f32;
        let mut start = 0;
        for part in text.splitn(columns, '|') {
            let wide: Vec<_> = part.encode_utf16().collect();
            let len = wide.len() as u32;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                let layout = fonts.dw.CreateTextLayout(&wide, format, (width / columns as f32 - 24.-gutter).max(1.), 1_000_000.)?;
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                layout.GetMetrics(&mut metrics)?;
                height = height.max(metrics.height);
                cells.push(Cell { layout, start, len });
            }
            start += len + 1;
        }
        Ok(Self { cells, height: height.ceil() + pad * 2., pad,gutter,number })
    }

    fn hit(&self, width: f32, x: f32, y: f32) -> u32 {
        let w = width / self.cells.len() as f32;
        let n = ((x / w) as usize).min(self.cells.len() - 1);
        let cell = &self.cells[n];
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut tail, mut inside) = (BOOL::default(), BOOL::default());
        unsafe { let _ = cell.layout.HitTestPoint(x - w * n as f32 - 12.-self.gutter, y - self.pad, &mut tail, &mut inside, &mut hit); }
        cell.start + (hit.textPosition + if tail.as_bool() { hit.length } else { 0 }).min(cell.len)
    }

    fn draw(&self, p: &Paint, x: f32, y: f32, width: f32, row: &Row, selected: (u32, u32), expanded: bool) {
        use Kind::*;
        let (fg, bg) = match row.kind {
            User => (TEXT, QUESTION),
            Choice(_,true) => (ACCENT,QUESTION),
            Choice(_,false) => (TEXT,SURFACE),
            Heading | Answer => (TEXT, BG),
            Progress => (MUTED, BG),
            Tool => match row.state {
                State::Failed => (NEG,MINUS),
                State::Declined | State::Stopped => (ACCENT,QUESTION),
                State::Running => (LINK,SURFACE),
                State::Passed => (POS,SURFACE),
                State::Unknown => (MUTED,SURFACE),
            },
            Label => (MUTED, SURFACE),
            Table => (TEXT, BG),
            Code => (TEXT, CODE),
            Output => (MUTED, CODE),
            Add => (POS, PLUS),
            Remove => (NEG, MINUS),
            Text => (TEXT, BG),
        };
        let h = self.height;
        let w = width / self.cells.len() as f32;
        if bg != BG { p.fill(x,y,width,h,bg); }
        match row.kind {
            User => p.fill(x,y,3.,h,ACCENT),
            Choice(_,selected) => {
                let edge=if selected { ACCENT } else { LINE };
                p.fill(x,y,width,1.,edge);
                p.fill(x,y+h-1.,width,1.,edge);
                p.fill(x,y,2.,h,edge);
                p.fill(x+width-1.,y,1.,h,edge);
            }
            Tool => {
                p.fill(x,y,width,1.,LINE);
                p.fill(x,y,3.,h,fg);
                for (dx,label) in [(100.,0),(52.,if expanded { 2 } else { 1 })] {
                    p.fill(x+width-dx,y+6.,43.,24.,LINE);
                    p.fill(x+width-dx+1.,y+7.,41.,22.,PANEL);
                    p.layout(x+width-dx+9.,y+8.,&p.fonts.tools[label],TEXT);
                }
            }
            Code | Add | Remove => {
                if let Some(layout) = &self.number {
                    p.fill(x+self.gutter,y,1.,h,LINE);
                    p.layout(x+6.,y+1.,layout,MUTED);
                }
            }
            Table => {
                p.fill(x,y,width,1.,LINE);
                p.fill(x,y+h-1.,width,1.,LINE);
                p.fill(x+width-1.,y,1.,h,LINE);
            }
            Answer | Progress => p.fill(x,y,width,1.,LINE),
            _ => {}
        }
        for (n, cell) in self.cells.iter().enumerate() {
            let left = x + w * n as f32;
            if row.kind == Table { p.fill(left, y, 1., h, LINE); }
            let (tx, ty) = (left + 12.+self.gutter, y + self.pad);
            let from = selected.0.saturating_sub(cell.start);
            let end = selected.1.saturating_sub(cell.start).min(cell.len);
            if end > from {
                let mut count = 0;
                unsafe {
                    let _ = cell.layout.HitTestTextRange(from, end-from, tx, ty, None, &mut count);
                    let mut hits = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                    if cell.layout.HitTestTextRange(from, end-from, tx, ty, Some(&mut hits), &mut count).is_ok() {
                        for b in hits { p.fill(b.left, b.top, b.width, b.height, SELECT); }
                    }
                }
            }
            p.layout(tx, ty, &cell.layout, fg);
        }
    }
}

pub struct Reader {
    pub history: History,
    // (消息行号, 0 表示本行，正数表示展开的详情行号 + 1)
    order: Vec<(usize, usize)>,
    expanded: HashSet<usize>,
    cache: HashMap<usize, Line>,
    nav_labels: HashMap<usize,(IDWriteTextLayout,IDWriteTextLayout)>,
    first: usize,
    offset: f32,
    pub nav_top: usize,
    pub nav: f32,
    width: f32,
    height: f32,
    end: bool,
    visible: Vec<(usize, f32)>,
    select: Option<(Position, Position)>,
    pub requested: Option<usize>,
    pub copying: bool,
    pub refresh: HashSet<usize>,
    search: Option<Search>,
    last_match: Option<(String,usize,usize)>,
    centered: bool,
}

impl Reader {
    pub fn reading_question(&self) -> Option<usize> {
        if self.following() { return None }
        let row = self.order.get(self.first)?.0;
        self.history.questions.partition_point(|(index,_)| *index<=row).checked_sub(1)
    }

    pub fn trial(&mut self, prompt: &str) {
        self.begin(prompt,"本地回放    /    示例回复");
    }

    pub fn begin(&mut self, prompt: &str, label: &str) {
        let start = self.history.rows.len();
        self.history.begin(prompt,label);
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        self.select = None;
        self.tail();
        self.nav_top = self.history.questions.len().saturating_sub(self.nav_count());
    }

    pub fn following(&self) -> bool {
        if self.centered || self.select.is_some() || self.searching() { return false }
        if self.end { return true }
        let Some(&(i,y)) = self.visible.last() else { return false };
        i+1 == self.order.len() && self.cache.get(&i).is_some_and(|line| y+line.height <= self.height+0.5)
    }

    pub fn append(&mut self, chunk: &str, follow: bool) -> bool {
        let start = self.history.rows.len();
        let visible = self.visible.last().is_some_and(|(i,_)| *i+1==self.order.len());
        self.invalidate_tail();
        self.history.append(chunk);
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        if follow && !self.searching() { self.end = true; }
        visible || follow
    }

    fn invalidate_tail(&mut self) {
        let tail = self.order.partition_point(|&(n,_)|n+1<self.history.rows.len());
        self.invalidate(tail);
    }

    fn invalidate(&mut self, i: usize) {
        self.cache.remove(&i);
        if self.last_match.as_ref().is_some_and(|m|m.1==i) { self.last_match=None; }
        if let Some(s) = &mut self.search && s.next==i { s.skip=None; }
    }

    pub fn operation(&mut self, op: Operation, follow: bool) {
        self.invalidate_tail();
        let start = self.history.rows.len();
        let row = self.history.operation(op);
        if self.expanded.contains(&row) { self.refresh.insert(row); }
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        self.invalidate(self.order.partition_point(|&(n,_)|n<row));
        if follow && !self.searching() && self.select.is_none() { self.end=true; }
    }

    pub fn finish(&mut self, stopped: bool) {
        self.invalidate_tail();
        for row in self.history.finish(stopped) {
            self.invalidate(self.order.partition_point(|&(n,_)|n<row));
        }
    }

    pub fn new(history: History) -> Self {
        let order = (0..history.rows.len()).map(|i| (i,0)).collect();
        Self { history, order, expanded: HashSet::new(), cache: HashMap::new(), nav_labels: HashMap::new(), first: 0, offset: 0., nav_top: 0, nav: 0.,
            width: 0., height: 0., end: false, visible: Vec::new(), select: None, requested: None, copying:false, refresh:HashSet::new(), search: None, last_match: None, centered: false }
    }

    pub fn jump(&mut self, n: usize) {
        self.clear_search();
        self.first = n.min(self.order.len()-1);
        self.offset = 0.;
        self.end = false;
    }

    fn clear_search(&mut self) {
        self.search = None;
        self.last_match = None;
        self.centered = false;
    }

    pub fn tail(&mut self) { self.clear_search(); self.select = None; self.end = true; }

    pub fn scroll(&mut self, dy: f32) {
        self.clear_search();
        self.offset += dy;
        self.end = false;
    }

    pub fn seek(&mut self, y: f32) {
        let f = ((y-HEADER-12.) / (self.height - 24.).max(1.)).clamp(0.,1.);
        if f == 1. { self.tail() } else { self.jump((f * self.order.len() as f32) as usize); }
    }

    fn row(&self, i: usize) -> &Row {
        let (index, inner) = self.order[i];
        let r = &self.history.rows[index];
        if inner == 0 { r } else { &r.details.as_ref().unwrap()[inner-1] }
    }

    fn text(&mut self, i: usize) -> &str {
        let (n, inner) = self.order[i];
        if inner == 0 { self.history.text(n) } else { &self.row(i).text }
    }

    fn measure(&mut self, i: usize, fonts: &Fonts) -> Result<f32> {
        if let Some(line) = self.cache.get(&i) { return Ok(line.height) }
        let row = self.row(i);
        let w = if row.kind == Kind::Tool { self.width-104. } else { self.width };
        let (kind,number)=(row.kind,row.number);
        let line = Line::new(kind,self.text(i),fonts,w,number)?;
        let height = line.height;
        self.cache.insert(i, line);
        Ok(height)
    }

    fn layout(&mut self, fonts: &Fonts) -> Result<()> {
        let last = self.order.len()-1;
        if self.centered && let Some(((a,start),(b,end))) = self.select {
            self.measure(a,fonts)?;
            let top = self.cache[&a].glyph_center(start);
            let mut bottom = 0.;
            for i in a..b {
                bottom += self.measure(i,fonts)?;
                if bottom > top+self.height { break }
            }
            self.measure(b,fonts)?;
            bottom += self.cache[&b].glyph_center(end.saturating_sub(1));
            self.first = a;
            self.offset = (if bottom-top > self.height { top } else { (top+bottom)/2. }) - self.height/2.;
        }
        if self.end {
            self.first = last;
            self.offset = self.measure(last, fonts)? - self.height;
            self.end = false;
        }
        while self.offset < 0. && self.first > 0 {
            self.first -= 1;
            self.offset += self.measure(self.first, fonts)?;
        }
        if !self.centered { self.offset = self.offset.max(0.); }
        while self.first < last {
            let h = self.measure(self.first, fonts)?;
            if self.offset < h { break }
            self.offset -= h;
            self.first += 1;
        }
        self.visible.clear();
        let mut y = -self.offset;
        for i in self.first..=last {
            self.visible.push((i, y));
            y += self.measure(i, fonts)?;
            if y >= self.height { break }
        }
        // 到底后从最后一行向上补满，不给末尾留一页空白。
        if !self.centered && y < self.height && (self.first > 0 || self.offset > 0.) {
            let missing = self.height-y;
            self.offset -= missing;
            let mut shift = missing;
            let mut extra = Vec::new();
            while self.offset < 0. && self.first > 0 {
                self.first -= 1;
                self.offset += self.measure(self.first, fonts)?;
                extra.push((self.first, -self.offset));
            }
            shift += self.offset.min(0.);
            for (_,y) in &mut self.visible { *y += shift; }
            for (_,y) in &mut extra { *y += self.offset.min(0.); }
            self.offset = self.offset.max(0.);
            extra.reverse();
            extra.append(&mut self.visible);
            self.visible = extra;
        }
        if self.cache.len() > self.visible.len()+64 {
            let lo = self.first.saturating_sub(16);
            let hi = self.first+self.visible.len()+16;
            self.cache.retain(|i,_| (lo..hi).contains(i));
        }
        Ok(())
    }

    fn nav_count(&self) -> usize { ((self.height-44.)/36.) as usize }

    pub fn nav_scroll(&mut self, delta: isize) {
        let max = self.history.questions.len().saturating_sub(self.nav_count());
        self.nav_top = self.nav_top.saturating_add_signed(delta).min(max);
    }

    pub fn draw(&mut self, p: &Paint, w: f32, h: f32) -> Result<()> {
        self.nav = if w >= 850. { NAV } else { 0. };
        self.draw_rows(p,w,h)
    }

    // 待办和计划单独显示，沿用正文的可视区排版，不画提问索引。
    pub fn draw_rows(&mut self, p: &Paint, w: f32, h: f32) -> Result<()> {
        let width = (w-self.nav-48.).max(96.);
        if width != self.width {
            self.cache.clear();
            self.width = width;
            self.offset = 0.;
        }
        self.height = (h-FOOT-HEADER).max(1.);
        self.layout(p.fonts)?;
        if self.nav > 0. {
            p.fill(0., HEADER, NAV, self.height, PANEL);
            p.fill(NAV-1., HEADER, 1., self.height, LINE);
            p.label(16., HEADER+12., 210., &format!("我的提问    {}",self.history.questions.len()), &p.fonts.bold, MUTED);
            let active = self.last_match.as_ref().map_or_else(|| if self.following() { self.order.len()-1 } else { self.first }, |m| m.1);
            let current = self.history.questions.partition_point(|(n,_)| *n <= self.order[active].0);
            self.nav_scroll(0);
            let visible = self.nav_top..self.nav_top+self.nav_count();
            self.nav_labels.retain(|i,_| visible.contains(i));
            for (i,(_,q)) in self.history.questions.iter().enumerate().skip(self.nav_top).take(self.nav_count()) {
                let y = HEADER + 44. + (i-self.nav_top) as f32 * 36.;
                let active = current == i+1;
                if active {
                    p.fill(8.,y,NAV-16.,34.,QUESTION);
                    p.fill(8.,y,3.,34.,ACCENT);
                }
                if let std::collections::hash_map::Entry::Vacant(slot) = self.nav_labels.entry(i) {
                    let label = |s: &str, fmt: &IDWriteTextFormat, w| unsafe {
                        let text = p.fonts.dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),fmt,w,23.)?;
                        text.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                        Ok::<_,windows::core::Error>(text)
                    };
                    slot.insert((label(&format!("{:02}",i+1),&p.fonts.small,36.)?,label(q,&p.fonts.bold,NAV-68.)?));
                }
                let (number,title) = &self.nav_labels[&i];
                unsafe {
                    p.gfx.brush.SetColor(&color(if active { ACCENT } else { MUTED }));
                    p.gfx.dc.DrawTextLayout(windows_numerics::Vector2 { X:17., Y:y+7. },number,&p.gfx.brush,D2D1_DRAW_TEXT_OPTIONS_CLIP);
                    p.gfx.brush.SetColor(&color(if active { ACCENT } else { TEXT }));
                    p.gfx.dc.DrawTextLayout(windows_numerics::Vector2 { X:52., Y:y+7. },title,&p.gfx.brush,D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
            }
        }
        let span = self.select.map(|(a,b)| (a.min(b), a.max(b)));
        unsafe { p.gfx.dc.PushAxisAlignedClip(&rect(self.nav, HEADER, w-self.nav, self.height), D2D1_ANTIALIAS_MODE_ALIASED); }
        for &(i, y) in &self.visible {
            let range = match span {
                Some(((a,l),(b,r))) if a <= i && i <= b => (if i==a {l} else {0}, if i==b {r} else {u32::MAX}),
                _ => (0,0),
            };
            self.cache[&i].draw(p,self.nav+20.,HEADER+y,width,self.row(i),range,self.expanded.contains(&self.order[i].0));
        }
        unsafe { p.gfx.dc.PopAxisAlignedClip(); }
        let n = self.order.len() as f32;
        let thumb = (self.height*self.visible.len() as f32/n).max(24.).min(self.height);
        let den = (self.order.len()-self.visible.len()).max(1);
        p.fill(w-9.,HEADER+(self.height-thumb)*self.first as f32/den as f32,6.,thumb,TRACK);
        Ok(())
    }

    fn index_at(&self, y: f32) -> Option<(usize, f32)> {
        let y = y - HEADER;
        let &(i, top) = self.visible.iter().rev().find(|(_, at)| *at <= y)?;
        Some((i,y-top))
    }

    fn hit(&self, x: f32, y: f32) -> Option<Position> {
        let (i, dy) = self.index_at(y)?;
        Some((i,self.cache.get(&i)?.hit(self.width, x-self.nav-20., dy)))
    }

    pub fn choose(&mut self,x:f32,y:f32) -> Option<usize> {
        let (i,dy)=self.index_at(y)?;
        if !(20. ..self.width+20.).contains(&x) || dy>=self.cache.get(&i)?.height { return None }
        let Kind::Choice(n,_)=self.row(i).kind else { return None };
        self.mark_choice(Some(n));
        Some(n)
    }

    pub fn mark_choice(&mut self, choice: Option<usize>) {
        for (i,row) in self.history.rows.iter_mut().enumerate().rev() {
            if let Kind::Choice(n,selected)=&mut row.kind {
                let on=Some(*n)==choice;
                if *selected==on { continue }
                *selected=on;
                if !row.continued && row.text.starts_with(['○','●']) {
                    row.text.replace_range(..'○'.len_utf8(),if on { "●" } else { "○" });
                    self.cache.remove(&i);
                }
            } else if row.kind!=Kind::Label { break }
        }
    }

    pub fn down(&mut self, x: f32, y: f32) -> bool {
        self.clear_search();
        self.select = None;
        if x < self.nav {
            if (HEADER+44. ..HEADER+44.+36.*self.nav_count() as f32).contains(&y) && let Some((index,_)) = self.history.questions.get(self.nav_top+((y-HEADER-44.)/36.) as usize) {
                self.jump(self.order.partition_point(|&(i,_)| i < *index));
            }
            return false
        }
        let Some((i,dy)) = self.index_at(y) else { return false };
        if !self.cache.get(&i).is_some_and(|l| dy < l.height) { return false }
        let (r, detail) = self.order[i];
        if detail == 0 && let Some(rows) = &mut self.history.rows[r].details {
            self.copying=(self.width-100. ..self.width-57.).contains(&(x-self.nav-20.)) && (6. ..30.).contains(&dy);
            if self.copying { self.requested=Some(r); return false }
            if self.expanded.remove(&r) {
                self.refresh.remove(&r);
                self.order.drain(i+1..i+1+rows.len());
                if self.history.outputs.contains_key(&r) { *rows = Vec::new(); }
                self.cache.retain(|&idx,_| idx <= i);
                self.visible.clear();
            } else if self.history.outputs.contains_key(&r) {
                self.requested = Some(r);
            } else {
                self.expand(r, Vec::new());
            }
            return false
        }
        if let Some(pos) = self.hit(x,y) { self.select = Some((pos,pos)); }
        self.select.is_some()
    }

    pub fn expand(&mut self, r: usize, extra: Vec<Row>) {
        let fresh = self.expanded.insert(r);
        let i = self.order.partition_point(|&(n,_)| n < r);
        let rows = self.history.rows[r].details.get_or_insert_with(Vec::new);
        let old = if fresh { 0 } else { rows.len() };
        if self.history.outputs.contains_key(&r) { *rows=extra; }
        else { rows.extend(extra); }
        let new = rows.len();
        self.order.splice(i+1..i+1+old, (1..=new).map(|n| (r,n)));
        // 异步返回期间用户可能已滚动、查找或选中文字。只移动这段之后的索引。
        let shift = |n: usize| if n<=i { n } else if n>i+old { n-old+new } else { n.min(i+new) };
        self.first=shift(self.first);
        if let Some((a,b))=&mut self.select { a.0=shift(a.0); b.0=shift(b.0); }
        if let Some((_,n,_))=&mut self.last_match {
            if *n>i && *n<=i+old { self.last_match=None; } else { *n=shift(*n); }
        }
        if let Some(s)=&mut self.search { s.next=shift(s.next); s.skip=None; }
        self.cache.retain(|&idx,_| idx <= i);
        self.visible.clear();
    }

    pub fn is_expanded(&self, index: usize) -> bool { self.expanded.contains(&index) }

    pub fn drag(&mut self, x: f32, y: f32) {
        if let Some(pos) = self.hit(x,y.max(HEADER)) && let Some(pair) = self.select.as_mut() { pair.1 = pos; }
    }

    pub fn selected(&mut self) -> String {
        let Some((start,end)) = self.select else { return String::new() };
        if start == end { return String::new() }
        let ((a,l),(b,r)) = (start.min(end), start.max(end));
        let mut result = String::new();
        for i in a..=b {
            if i>a && !self.row(i).continued { result.push_str("\r\n"); }
            let text = self.text(i);
            let from = if i == a { l as usize } else { 0 };
            let to = if i == b { r as usize } else { usize::MAX };
            let part: Vec<_> = text.encode_utf16().take(to).skip(from).collect();
            result.push_str(&String::from_utf16_lossy(&part));
        }
        if self.history.cache_error { String::new() } else { result }
    }

    pub fn start_search(&mut self, query: String) {
        self.find(query,false);
    }

    pub fn find(&mut self, query: String, reverse: bool) {
        if query.is_empty() {
            if self.last_match.is_some() { self.select = None; }
            self.clear_search();
            return
        }
        let last = self.last_match.as_ref().filter(|m| m.0==query);
        let next = last.map_or(self.first, |m| m.1);
        let skip = last.map(|m| m.2);
        self.search = Some(Search { query, next, remaining: self.order.len()+usize::from(skip.is_some()), reverse, skip });
    }

    fn find_in(&mut self, i: usize, s: &Search) -> Option<(usize,Position,Position)> {
        // 只拼接可能跨越软分段的短后缀，普通行直接借用原文。
        let mut extra = String::new();
        let mut j = i+1;
        while j < self.order.len() && self.row(j).continued && extra.len() < s.query.len() {
            let part = self.text(j);
            extra.push_str(&part[..part.ceil_char_boundary(s.query.len().min(part.len()))]);
            j += 1;
        }
        let base = self.text(i);
        let len = base.len();
        let joined;
        let line = if extra.is_empty() { base } else { joined = [base,&extra].concat(); &joined };
        let at = if s.reverse {
            let stop = s.skip.unwrap_or(line.len()).min(line.len());
            line[..stop].rmatch_indices(&s.query).find(|(n,_)| *n<len)?.0
        } else {
            let from = s.skip.map_or(0, |n| n+s.query.len());
            if from>=len { return None }
            let at = from + line[from..].find(&s.query)?;
            if at>=len { return None }
            at
        };
        let start = line[..at].encode_utf16().count() as u32;
        let mut end = at+s.query.len();
        let mut k = i;
        while end > self.text(k).len() { end -= self.text(k).len(); k += 1; }
        Some((at,(i,start),(k,self.text(k)[..end].encode_utf16().count() as u32)))
    }

    pub fn searching(&self) -> bool { self.search.is_some() }

    // 分段查找，每段结束都把执行权交回窗口消息循环。
    pub fn search_slice(&mut self) -> Option<bool> {
        let mut s = self.search.take()?;
        let start = std::time::Instant::now();
        while s.remaining > 0 {
            let i = s.next;
            let hit = self.find_in(i,&s);
            if self.history.cache_error { return Some(false) }
            if let Some((at,from,to)) = hit {
                self.jump(i);
                self.select = Some((from,to));
                self.last_match = Some((s.query,i,at));
                self.centered = true;
                let current = self.history.questions.partition_point(|(n,_)| *n <= self.order[i].0);
                self.nav_top = current.saturating_sub(1+self.nav_count()/2);
                return Some(true)
            }
            s.skip = None;
            s.next = if s.reverse { i.checked_sub(1).unwrap_or(self.order.len()-1) } else { (i+1)%self.order.len() };
            s.remaining -= 1;
            if s.remaining % 128 == 0 && start.elapsed().as_millis() >= 2 {
                self.search = Some(s);
                return None
            }
        }
        Some(false)
    }

    #[cfg(test)]
    pub fn cached(&self) -> usize { self.cache.len() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_continues_inside_the_same_line_and_across_wrapped_parts() {
        let line = format!("匹配匹配{}BC","a".repeat(4083));
        let json = format!(r#"{{"role":"assistant","content":"{line}"}}"#);
        let mut r = Reader::new(crate::history::parse(json.as_bytes(),None).unwrap());
        for col in [0,2,0] {
            r.start_search("匹配".into());
            while r.searching() { r.search_slice(); }
            assert_eq!(r.select.unwrap().0,(1,col));
        }
        r.start_search("BC".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"BC");
        r.select = Some(((1,0),(2,1)));
        assert_eq!(r.selected(),line);
    }

    #[test]
    fn center_uses_wrapped_glyph_after_resize_and_stops_when_user_scrolls() {
        let fonts = Fonts::new().unwrap();
        let data = format!(r#"{{"role":"assistant","content":"{}目标{}"}}"#, "前文".repeat(150), "后文".repeat(170));
        let mut r = Reader::new(crate::history::parse(data.as_bytes(),None).unwrap());
        r.start_search("目标".into());
        while r.searching() { r.search_slice(); }
        for (w,h) in [(720.,420.),(330.,540.),(960.,300.)] {
            r.width = w;
            r.height = h;
            r.cache.clear();
            r.layout(&fonts).unwrap();
            let y = r.visible.iter().find(|(i,_)| *i==1).unwrap().1;
            assert!((y+r.cache[&1].glyph_center(300)-h/2.).abs()<1.);
        }
        r.scroll(30.);
        r.layout(&fonts).unwrap();
        assert!(!r.centered);
    }

    #[test]
    fn live_chunks_do_not_move_history_or_change_selected_text() {
        let fonts = Fonts::new().unwrap();
        let mut r = Reader::new(History::demo(12));
        r.width = 510.;
        r.height = 360.;
        r.trial("中文输入\nsecond line");
        r.layout(&fonts).unwrap();
        assert!(r.following());
        r.append(&"中😀文\n".repeat(1024),true);
        r.layout(&fonts).unwrap();
        assert!(r.following());
        r.scroll(-215.);
        r.layout(&fonts).unwrap();
        let anchor = (r.first,r.offset);
        assert!(!r.following());
        r.append("new text",false);
        r.layout(&fonts).unwrap();
        assert_eq!(anchor,(r.first,r.offset));
        r.start_search("中文输入".into());
        while r.searching() { r.search_slice(); }
        r.append("。",false);
        assert_eq!(r.selected(),"中文输入");
    }

    #[test]
    fn late_completion_refreshes_open_output_without_moving_selection() {
        let fonts=Fonts::new().unwrap();
        let mut r=Reader::new(History::welcome(true));
        r.width=640.;
        r.height=580.;
        r.begin("查看日志","Codex");
        let item=|done| {
            let raw=if done { r#"{"type":"commandExecution","id":"a","command":"cargo test","status":"completed","exitCode":0,"aggregatedOutput":"first\nsecond"}"# }
                else { r#"{"type":"commandExecution","id":"a","command":"cargo test","status":"inProgress"}"# };
            Operation::new(crate::json::Json::parse(raw).unwrap().into(),Default::default(),done).unwrap()
        };
        r.operation(item(false),true);
        let at=r.history.rows.len()-1;
        let source=r.history.outputs[&at].clone();
        r.expand(at,source.load().unwrap());
        r.append("继续读这里",false);
        r.start_search("继续读这里".into());
        while r.searching() { r.search_slice(); }
        r.operation(item(true),false);
        assert!(r.refresh.contains(&at));
        assert!(!source.same_version(&r.history.outputs[&at]));
        r.expand(at,r.history.outputs[&at].load().unwrap());
        r.layout(&fonts).unwrap();
        assert_eq!(r.selected(),"继续读这里");
        assert!(r.history.rows[at].text.contains("测试通过"));
        assert_eq!(r.history.rows[at].details.as_ref().unwrap().last().unwrap().text,"second");
    }

    #[test]
    fn blank_space_below_questions_is_not_a_hidden_target() {
        let mut r = Reader::new(History::demo(5));
        r.height = 126.;
        r.nav = NAV;
        r.down(32.,HEADER+122.);
        assert_eq!(r.first,0);
    }

    #[test]
    fn viewport_selection_and_expansion() {
        let fonts = Fonts::new().unwrap();
        let mut r = Reader::new(History::demo(120));
        r.width = 500.;
        r.height = 540.;
        r.layout(&fonts).unwrap();
        let y = HEADER + r.visible[1].1 + 10.;
        assert!(r.down(32., y));
        r.drag(130., y);
        assert!(r.selected().starts_with("第 1 轮"));
        let tool = HEADER + r.visible[4].1 + 10.;
        let len = r.order.len();
        r.down(65., tool);
        assert!(r.order.len() > len);
        r.layout(&fonts).unwrap();
        r.down(65., tool);
        assert_eq!(r.order.len(), len);
        r.start_search("第 120 轮".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"第 120 轮");
        r.layout(&fonts).unwrap();
        assert!(r.first > len - 50);
        r.tail();
        r.layout(&fonts).unwrap();
        let (last, y) = *r.visible.last().unwrap();
        assert_eq!(last,len-1);
        assert_eq!(y+r.cache[&last].height,r.height);
        r.scroll(10000.);
        r.layout(&fonts).unwrap();
        assert_eq!(r.visible.last().unwrap().0,len-1);
        for _ in 0..500 {
            r.scroll(-360.);
            r.layout(&fonts).unwrap();
            assert!(r.cache.len() <= r.visible.len()+64);
        }
        assert_eq!(r.first,0);
    }
}
