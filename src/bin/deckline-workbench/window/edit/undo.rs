use super::*;

#[derive(Default)]
pub(in crate::window) struct Undo {
    past:Vec<Step>,
    future:Vec<Step>,
}
type Step=(String,u32,u32);
thread_local! {
    static STACKS:RefCell<std::collections::HashMap<usize,Undo>>=RefCell::new(Default::default());
}

fn snapshot(hwnd:HWND)->Step {
    unsafe {
        let mut text=vec![0;GetWindowTextLengthW(hwnd) as usize+1];
        let n=GetWindowTextW(hwnd,&mut text) as usize;
        let (mut a,mut b)=(0u32,0u32);
        SendMessageW(hwnd,0xb0,Some(WPARAM((&raw mut a) as usize)),Some(LPARAM((&raw mut b) as isize)));
        (String::from_utf16_lossy(&text[..n]),a,b)
    }
}

pub(super) fn discard(hwnd:HWND)->Undo {
    STACKS.with_borrow_mut(|m|m.remove(&(hwnd.0 as usize))).unwrap_or_default()
}

pub(super) fn record(hwnd:HWND,before:Step) {
    let now=snapshot(hwnd);
    if before.0==now.0 { return }
    STACKS.with_borrow_mut(|m|{
        let history=m.entry(hwnd.0 as usize).or_default();
        history.future.clear();
        history.past.push(before);
        while history.past.len()>64 || history.past.iter().map(|v|v.0.len()).sum::<usize>()>4*1024*1024 {
            history.past.remove(0);
        }
    });
}

pub(super) fn before(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Step> {
    let editing=matches!(msg,WM_CUT|WM_PASTE|WM_CLEAR|0xc2) || msg==WM_KEYDOWN && wp.0==46 ||
        msg==WM_CHAR && matches!(wp.0,8|13|32..) || msg==0x10f && lp.0&0x800!=0;
    editing.then(||snapshot(hwnd))
}

impl Edit {
    pub(in crate::window) fn take_history(&self)->Undo { discard(self.hwnd) }

    pub(in crate::window) fn set_history(&self,stack:Undo) {
        STACKS.with_borrow_mut(|m|m.insert(self.hwnd.0 as usize,stack));
    }

    pub(in crate::window) fn undo(&self,redo:bool) {
        let mut stack=self.take_history();
        let (from,to)=if redo { (&mut stack.future,&mut stack.past) } else { (&mut stack.past,&mut stack.future) };
        if let Some((text,a,b))=from.pop() {
            to.push(snapshot(self.hwnd));
            self.replace(&text);
            self.select(a,b);
        }
        self.set_history(stack);
    }
}

#[test]
fn word_delete_respects_selection_and_native_offsets() {
    let hwnd=create().unwrap();
    let a=App::new(hwnd).unwrap();
    a.draft.replace("😀one中文");
    a.draft.select(5,5);
    a.draft.delete_word(false);
    assert_eq!(a.draft.text(),"😀中文");
    a.draft.delete_word(true);
    assert_eq!(a.draft.text(),"😀");
    a.draft.select(0,2);
    a.draft.delete_word(true);
    assert!(a.draft.text().is_empty());
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn undo_survives_switch_and_close() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.draft.insert("一");
    a.draft.insert("😀");
    assert!(a.create_slot());
    a.select_slot(0);
    a.draft.undo(false);
    assert_eq!(a.draft.text(),"一");
    a.draft.undo(false);
    assert_eq!(a.draft.text(),"");
    a.draft.undo(true);
    a.close_slot(0);
    a.close_slot(0);
    a.reopen_tab();
    assert_eq!(a.draft.text(),"一");
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
