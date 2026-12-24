//! 工具调用摘要与回放。
use super::*;
use crate::operation::{Operation,State};

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Tool {
    pub(super) name:String,
    pub(super) state:String,
    pub(super) at:Option<usize>,
    pub(super) target:String,
    pub(super) detail:String,
}

impl Tool {
    pub(super) fn read(name:&str,state:&str)->Self {
        let clean=|s:&str|s.chars().filter(|c|!c.is_control()).take(80).collect();
        Self { name:clean(name),state:clean(state),at:None,target:String::new(),detail:String::new() }
    }

    pub(super) fn save(&self)->String {
        let suffix=self.at.map_or_else(String::new,|n|format!(",{n},{}",quote(&self.target)));
        format!("[{},{}{suffix}]",quote(&self.name),quote(&self.state))
    }

    pub(super) fn load(v:&Json)->Option<Self> {
        let [name,state,rest @ ..]=v.arr() else { return None };
        let mut tool=Self::read(name.str()?,state.str()?);
        match rest {
            []=>{},
            [n,s]=>{ tool.at=Some(n.num()? as usize); tool.target=s.str()?.into(); }
            _=>return None,
        }
        Some(tool)
    }

    pub(super) fn label(&self)->&str {
        match self.name.as_str() {
            "invoke_subagent"=>"子代理 · 启动",
            "send_message"=>"子代理 · 发消息",
            "manage_subagents"=>"子代理 · 管理",
            "run_workflow"=>"子代理 · 工作流",
            "read_file"|"view_file"=>"读取文件",
            "list_dir"|"list_directory"=>"查看目录",
            "grep_search"|"search_file_content"=>"搜索内容",
            "find_by_name"|"glob"=>"查找文件",
            "run_command"|"run_shell_command"=>"运行命令",
            "write_to_file"|"write_file"=>"写入文件",
            "edit_file"|"replace_file_content"|"multi_replace_file_content"|"replace"=>"修改文件",
            ""=>"工具调用",
            name=>name,
        }
    }

    pub(super) fn state(&self)->State {
        match self.state.as_str() {
            "completed"=>State::Passed,
            // 只读规则拦下的是模型自己的尝试，不是用户拒绝。它还会接着答完，答复照常交付。
            "failed"|"error"|"readonly"=>State::Failed,
            "denied"|"rejected"=>State::Declined,
            "cancelled"|"canceled"=>State::Stopped,
            "running"=>State::Running,
            _=>State::Unknown,
        }
    }


    pub(super) fn operation(&self,tree:&str)->Operation {
        let (state,label)=match self.state() {
            State::Passed=>(State::Passed,"已完成"),
            State::Failed if self.state=="readonly"=>(State::Failed,"只读已拦截"),
            State::Failed=>(State::Failed,"失败"),
            State::Declined=>(State::Declined,"已拒绝"),
            State::Stopped=>(State::Stopped,"已取消"),
            _=>(State::Unknown,"结果待核对"),
        };
        let mut title=self.label().to_string();
        if !self.target.is_empty() { title+=&format!(" {}",local_name(tree,Path::new(&self.target))); }
        title+=&format!(" · {label}");
        if let Some(data)=Json::parse(&self.detail) && let [path,out,diff]=data.arr() {
            return Operation::with_patch("",&self.name,title,state,path.str().unwrap_or(""),out.str().unwrap_or(""),diff.str().unwrap_or(""))
        }
        Operation::local("",&self.name,title,state,&self.target,"旧记录或超出保存上限，仅保留操作摘要")
    }
}
