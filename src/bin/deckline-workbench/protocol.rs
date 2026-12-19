//! 工作台与后台传递的值。会话和轮次沿用工作台编号，服务自己的字符串编号只在各自协议内使用。
use crate::json::Json;
use std::sync::atomic::{AtomicU64,Ordering};

pub type SessionId=u64;
pub type TurnId=u64;
pub type RequestId=u64;

// 工作台和后台各自分配编号。随机前缀避免重开窗口复用旧按钮，保留 JSON 精确整数范围。
pub fn next_key()->u64 {
    static NEXT:std::sync::LazyLock<AtomicU64>=std::sync::LazyLock::new(||{
        let seed=unsafe { windows::Win32::System::Com::CoCreateGuid() }.expect("session GUID").data1;
        AtomicU64::new(((seed as u64)<<20)+1)
    });
    NEXT.fetch_add(1,Ordering::Relaxed)
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Line { Heading,Text,Label,Code,Add,Remove }

pub enum Part {
    Line(Line,String),
    Patch(Json),
}

#[derive(Default)]
pub struct Preview(pub Vec<Part>);

impl Preview {
    pub fn line(&mut self,kind:Line,text:&str) { self.0.push(Part::Line(kind,text.into())); }
    pub fn patch_preview(&mut self,item:&Json) { self.0.push(Part::Patch(item.clone())); }
}

// 归档按原顺序逐项交付，避免恢复长对话时再复制整份记录。
pub enum Record {
    Claude { question:String,usage:Option<crate::claude::usage::Tokens> },
    Gemini { question:String,images:Vec<String> },
    Receipt { prompt:String,returning:bool,followup:bool,answers:Vec<(String,String)> },
    Tool(crate::operation::Operation),
    Text(String),
    Note(String),
    End,
}

/// 规则 7：系统提示层的简洁排版引导。Codex 走 developerInstructions，Claude 接在系统提示末尾，不进用户消息，用户原文不变。
pub const STYLE_GUIDE:&str="回答排版：先写结论，再列依据和待确认事项；少复述用户原文和上文；能用列表或表格就不用长段落。";
