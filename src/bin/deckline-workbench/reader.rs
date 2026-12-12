//! 视口锚定在首行和行内偏移。只有经过视口的行才调用 DirectWrite，翻页不遍历历史。
use crate::{history::{History, Kind, Row}, style::*};
use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::{Direct2D::*, DirectWrite::*};
use windows::core::{BOOL, Result};

type Position = (usize, u32);

struct Cell {
    layout: IDWriteTextLayout,
    start: u32,
    len: u32,
}

struct Line {
    cells: Vec<Cell>,
    height: f32,
    pad: f32,
}

impl Line {
    fn new(kind: Kind, text: &str, fonts: &Fonts, width: f32) -> Result<Self> {
        use Kind::*;
        let (format, pad) = match kind {
            Code | Add | Remove | Output => (&fonts.mono, 1.),
            Label => (&fonts.small, 4.),
            Heading => (&fonts.title, 6.),
            Progress | Answer | Tool => (&fonts.bold, 7.),
            User => (&fonts.body, 6.),
            Table => (&fonts.body, 5.),
            Text => (&fonts.body, 3.),
        };
        let mut cells = Vec::new();
        let columns = if kind == Table { text.matches('|').count() + 1 } else { 1 };
        let mut height = 21_f32;
        let mut start = 0;
        for part in text.splitn(columns, '|') {
            let wide: Vec<_> = part.encode_utf16().collect();
            let len = wide.len() as u32;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                let layout = fonts.dw.CreateTextLayout(&wide, format, (width / columns as f32 - 24.).max(1.), 1_000_000.)?;
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                layout.GetMetrics(&mut metrics)?;
                height = height.max(metrics.height);
                cells.push(Cell { layout, start, len });
            }
            start += len + 1;
        }
        Ok(Self { cells, height: height.ceil() + pad * 2., pad })
    }

    fn hit(&self, width: f32, x: f32, y: f32) -> u32 {
        let w = width / self.cells.len() as f32;
        let n = ((x / w) as usize).min(self.cells.len() - 1);
        let cell = &self.cells[n];
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut tail, mut inside) = (BOOL::default(), BOOL::default());
        unsafe { let _ = cell.layout.HitTestPoint(x - w * n as f32 - 12., y - self.pad, &mut tail, &mut inside, &mut hit); }
        cell.start + (hit.textPosition + if tail.as_bool() { hit.length } else { 0 }).min(cell.len)
    }

    fn draw(&self, p: &Paint, x: f32, y: f32, width: f32, row: &Row, selected: (u32, u32), expanded: bool) {
        use Kind::*;
        let (fg, bg) = match row.kind {
            User => (TEXT, QUESTION),
            Heading | Answer => (TEXT, BG),
            Progress => (MUTED, BG),
            Tool => (LINK, SURFACE),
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
            Tool => {
                p.fill(x,y,width,1.,LINE);
                p.label(x+width-54.,y+7.,54.,if expanded { "− 收起" } else { "+ 展开" }, &p.fonts.small, MUTED);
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
            let (tx, ty) = (left + 12., y + self.pad);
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
    search: Option<(String,usize,usize)>,
}

impl Reader {
    pub fn new(history: History) -> Self {
        let order = (0..history.rows.len()).map(|i| (i,0)).collect();
        Self { history, order, expanded: HashSet::new(), cache: HashMap::new(), first: 0, offset: 0., nav_top: 0, nav: 0.,
            width: 0., height: 0., end: false, visible: Vec::new(), select: None, requested: None, search: None }
    }

    pub fn jump(&mut self, n: usize) {
        self.search = None;
        self.first = n.min(self.order.len()-1);
        self.offset = 0.;
        self.end = false;
    }

    pub fn tail(&mut self) { self.search = None; self.end = true; }

    pub fn scroll(&mut self, dy: f32) {
        self.search = None;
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
        if inner == 0 { self.history.pages.text(&self.history.rows,n) } else { &self.row(i).text }
    }

    fn measure(&mut self, i: usize, fonts: &Fonts) -> Result<f32> {
        if let Some(line) = self.cache.get(&i) { return Ok(line.height) }
        let row = self.row(i);
        let w = if row.kind == Kind::Tool { self.width-56. } else { self.width };
        let line = Line::new(row.kind, self.text(i), fonts, w)?;
        let height = line.height;
        self.cache.insert(i, line);
        Ok(height)
    }

    fn layout(&mut self, fonts: &Fonts) -> Result<()> {
        let last = self.order.len()-1;
        if self.end {
            self.first = last;
            self.offset = self.measure(last, fonts)? - self.height;
            self.end = false;
        }
        while self.offset < 0. && self.first > 0 {
            self.first -= 1;
            self.offset += self.measure(self.first, fonts)?;
        }
        self.offset = self.offset.max(0.);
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
        if y < self.height && (self.first > 0 || self.offset > 0.) {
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

    pub fn draw(&mut self, p: &Paint, w: f32, h: f32) -> Result<()> {
        self.nav = if w >= 850. { NAV } else { 0. };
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
            let current = self.history.questions.partition_point(|(n,_)| *n <= self.order[self.first].0);
            for (i,(_,q)) in self.history.questions.iter().enumerate().skip(self.nav_top) {
                let y = HEADER + 44. + (i-self.nav_top) as f32 * 36.;
                if y+36. > h-FOOT { break }
                let active = current == i+1;
                if active {
                    p.fill(8.,y,NAV-16.,34.,QUESTION);
                    p.fill(8.,y,3.,34.,ACCENT);
                }
                p.label(17.,y+7.,36.,&format!("{:02}", i+1),&p.fonts.small, if active { ACCENT } else { MUTED });
                p.label(52.,y+7.,NAV-68.,q,&p.fonts.bold,if active { ACCENT } else { TEXT });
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

    pub fn down(&mut self, x: f32, y: f32) -> bool {
        self.search = None;
        self.select = None;
        if x < self.nav {
            if y >= HEADER+44. && let Some((index,_)) = self.history.questions.get(self.nav_top+((y-HEADER-44.)/36.) as usize) {
                self.jump(self.order.partition_point(|&(i,_)| i < *index));
            }
            return false
        }
        let Some((i,dy)) = self.index_at(y) else { return false };
        if !self.cache.get(&i).is_some_and(|l| dy < l.height) { return false }
        let (r, detail) = self.order[i];
        if detail == 0 && let Some(rows) = &mut self.history.rows[r].details {
            if self.expanded.remove(&r) {
                self.order.drain(i+1..i+1+rows.len());
                if let Some(output) = self.history.outputs.get(&r) {
                    rows.truncate(output.original);
                    rows.shrink_to_fit();
                }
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
        self.search = None;
        if !self.expanded.insert(r) { return }
        let i = self.order.partition_point(|&(n,_)| n < r);
        let rows = self.history.rows[r].details.get_or_insert_with(Vec::new);
        rows.extend(extra);
        self.order.splice(i+1..i+1, (1..=rows.len()).map(|n| (r,n)));
        if i < self.first { self.first += rows.len(); }
        self.cache.retain(|&idx,_| idx <= i);
        self.select = None;
        self.visible.clear();
    }

    pub fn drag(&mut self, x: f32, y: f32) {
        if let Some(pos) = self.hit(x,y.max(HEADER)) && let Some(pair) = self.select.as_mut() { pair.1 = pos; }
    }

    pub fn selected(&mut self) -> String {
        let Some((start,end)) = self.select else { return String::new() };
        if start == end { return String::new() }
        let ((a,l),(b,r)) = (start.min(end), start.max(end));
        let mut result = Vec::new();
        for i in a..=b {
            let text = self.text(i);
            let from = if i == a { l as usize } else { 0 };
            let to = if i == b { r as usize } else { usize::MAX };
            let part: Vec<_> = text.encode_utf16().take(to).skip(from).collect();
            result.push(String::from_utf16_lossy(&part));
        }
        result.join("\r\n")
    }

    pub fn start_search(&mut self, query: String) {
        self.search = (!query.is_empty()).then_some((query,self.first+1,self.order.len()));
    }

    pub fn searching(&self) -> bool { self.search.is_some() }

    // 分段查找，每段结束都把执行权交回窗口消息循环。
    pub fn search_slice(&mut self) -> Option<bool> {
        let (query,mut next,mut left) = self.search.take()?;
        let start = std::time::Instant::now();
        while left > 0 {
            let i = next % self.order.len();
            let text = self.text(i);
            if let Some(at) = text.find(&query) {
                let from = text[..at].encode_utf16().count() as u32;
                self.select = Some(((i,from),(i,from+query.encode_utf16().count() as u32)));
                self.jump(i);
                let current = self.history.questions.partition_point(|(n,_)| *n <= self.order[i].0);
                self.nav_top = current.saturating_sub(3);
                return Some(true)
            }
            next += 1;
            left -= 1;
            if left % 128 == 0 && start.elapsed().as_millis() >= 2 {
                self.search = Some((query,next,left));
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
