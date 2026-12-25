// 两个入口共享协议和模型实现。这里不引入窗口、阅读器、图形设备或字体。
#[allow(dead_code)]
mod json;
mod language;
#[allow(dead_code)]
mod fault;
#[allow(dead_code)]
mod clock;
#[allow(dead_code)]
mod projects;
// 各入口只消费共享模块中属于自己的一侧。模型启动、解析和守卫代码由 Host 使用，
// 归档和控件数据由工作台使用。保持原模块路径以复用同一套协议测试。
#[allow(dead_code)]
mod protocol;
#[allow(dead_code)]
mod events;
#[allow(dead_code)]
mod block;
#[allow(dead_code)]
mod operation;
#[allow(dead_code)]
mod patch;
#[allow(dead_code)]
mod protected;
#[allow(dead_code)]
mod process;

#[allow(dead_code)]
mod profile;
#[allow(dead_code)]
mod roles;
#[allow(dead_code)]
mod relay_text;
#[allow(dead_code)]
mod members;
#[allow(dead_code)]
mod kit;
#[allow(dead_code)]
mod dispatch;
#[allow(dead_code)]
mod ask;
#[allow(dead_code)]
mod guard;
#[allow(dead_code)]
mod codex;
#[path = "claude/executable.rs"]
mod claude_exe;
#[allow(dead_code)]
mod claude;
#[allow(dead_code)]
mod gemini;
mod wire;
#[allow(dead_code)]
mod receipt;
#[allow(dead_code)]
mod transport;
