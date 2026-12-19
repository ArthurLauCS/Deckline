//! 仅复用本机用户设置中已启用的三项检查。按工具重新构造命令，不把配置里的命令行交给 shell。
use super::*;
use std::{env,fs,path::{Path,PathBuf}};

#[derive(Default)]
pub(super) struct Checks {
    guard:Option<PathBuf>,
    doctor:Option<PathBuf>,
    lint:Option<PathBuf>,
}

fn interpreter(name:&str)->Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).filter(|p|p.is_absolute())
        .map(|p|p.join(name)).find(|p|p.is_file())
}

impl Checks {
    pub(super) fn load()->Self {
        let Some(home)=env::var_os("USERPROFILE").map(PathBuf::from).filter(|s|s.is_absolute()) else { return Self::default() };
        let settings=home.join(".claude/settings.json");
        let Some(j)=fs::read_to_string(settings).ok().and_then(|s|Json::parse(s.trim_start_matches('\u{feff}'))) else { return Self::default() };
        Self::parse(&home,&j)
    }

    fn parse(home:&Path,j:&Json)->Self {
        let mut checks=Self::default();
        if j.get("disableAllHooks").bool() { return checks }
        let config=home.join(".claude/skills/claude-config");
        for (event,matcher) in [("PreToolUse","Bash|PowerShell"),("PostToolUse","Edit|Write|MultiEdit")] {
            for group in j.get("hooks").get(event).arr() {
                if group.get("matcher").str()!=Some(matcher) || group.get("if")!=&Json::Null { continue }
                for hook in group.get("hooks").arr() {
                    if hook.get("type").str()!=Some("command") || hook.get("if")!=&Json::Null || hook.get("async").bool() { continue }
                    let Some(cmd)=hook.get("command").str() else { continue };
                    let lower=cmd.replace('\\',"/");
                    let base=config.to_string_lossy().replace('\\',"/");
                    if event=="PreToolUse" && lower==format!("node {base}/auto-session-guard.js") {
                        checks.guard=Some(config.join("auto-session-guard.js"));
                    } else if event=="PostToolUse" {
                        if lower==format!("node {base}/doctor-scan.js --hook") { checks.doctor=Some(config.join("doctor-scan.js")); }
                        if let Some(path)=lower.strip_prefix("python ").and_then(|s|s.strip_suffix(" --hook"))
                            && path.ends_with("/FpsLint/fps/fpslint.py") && Path::new(path).is_absolute()
                            && !path.contains("..") && !path.starts_with("//") && !path.contains(char::is_whitespace) {
                            checks.lint=Some(PathBuf::from(path));
                        }
                    }
                }
            }
        }
        checks
    }

    // 由 Claude Code 按原生 PostToolUse 语义执行，失败原因能返回给 Claude。
    pub(super) fn after_write(&self)->Result<String,&'static str> {
        let mut hooks=Vec::new();
        for (script,exe,flags,timeout) in [
            (&self.lint,"python.exe"," -I",30),(&self.doctor,"node.exe","",10),
        ] {
            let Some(path)=script else { continue };
            let exe=interpreter(exe).ok_or("未找到文件检查需要的 Python 或 Node.js")?;
            if !path.is_file() { return Err("找不到已配置的文件检查脚本，请检查 Claude 设置") }
            let safe=|p:&Path|p.to_str().filter(|s|!s.contains(['"','\n','\r','$','%','!','\u{60}'])).map(|s|s.replace('\\',"/"));
            let (Some(exe),Some(path))=(safe(&exe),safe(path)) else { return Err("文件检查脚本路径无法安全启动") };
            let command=quote(&format!("\"{exe}\"{flags} \"{path}\" --hook"));
            hooks.push(format!(r#"{{"type":"command","command":{command},"timeout":{timeout}}}"#));
        }
        if hooks.is_empty() { return Ok(String::new()) }
        Ok(format!(r#",{{"matcher":"Edit|Write","hooks":[{}]}}"#,hooks.join(",")))
    }

    pub(super) fn guard(&self,dir:&Path,command:&str)->Result<(),&'static str> {
        let Some(script)=&self.guard else { return Ok(()) };
        let payload=format!(r#"{{"hook_event_name":"PreToolUse","tool_name":"Bash","cwd":{},"tool_input":{{"command":{}}}}}"#,
            quote(&dir.to_string_lossy()),quote(command));
        Self::run_guard(script,payload,"本机守卫拒绝了命令，请检查 Git 文案和操作授权")
    }

    // 仅复用已启用的派单守卫旁的 H12 脚本。完整权限不执行派单授权判断或写后检查。
    pub(super) fn message(&self,event:String)->Result<(),&'static str> {
        let Some(script)=&self.guard else { return Ok(()) };
        Self::run_guard(&script.with_file_name("git-message-guard.js"),event,"H12 禁止署名、AI 声明、提及或指定评审人，请核对 Git 文案")
    }

    fn run_guard(script:&Path,payload:String,denied:&'static str)->Result<(),&'static str> {
        let unavailable="本机命令检查未完成，已阻止执行";
        let exe=interpreter("node.exe").ok_or(unavailable)?;
        let mut child=Command::new(exe).arg(script).current_dir(script.parent().ok_or(unavailable)?)
            .env_remove("NODE_OPTIONS").creation_flags(0x08000000).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn().map_err(|_|unavailable)?;
        let mut pipe=child.stdin.take().unwrap();
        let writer=thread::spawn(move ||pipe.write_all(payload.as_bytes()));
        let limit=Instant::now()+Duration::from_secs(5);
        let status=loop {
            match child.try_wait() {
                Ok(None) if Instant::now()<limit=>thread::sleep(Duration::from_millis(15)),
                Ok(Some(exit))=>break exit.code(),
                _=>{ let _=child.kill(); let _=child.wait(); break None }
            }
        };
        // 手动会话下脚本可能直接退出，不读取 stdin。
        let _=writer.join();
        match status {
            Some(0)=>Ok(()),
            Some(2)=>Err(denied),
            _=>Err(unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_only_the_expected_checks_and_deduplicates_them() {
        let cfg=Json::parse(r#"{"hooks":{"PreToolUse":[{"matcher":"Bash|PowerShell","hooks":[
            {"type":"command","command":"node C:/home/.claude/skills/claude-config/auto-session-guard.js"}]}],
            "PostToolUse":[{"matcher":"Edit|Write|MultiEdit","hooks":[
            {"type":"command","command":"node C:/other/.claude/skills/claude-config/doctor-scan.js --hook"},
            {"type":"command","command":"python C:/Tools/FpsLint/fps/fpslint.py --hook"},
            {"type":"command","command":"python C:/Tools/FpsLint/fps/fpslint.py --hook"},
            {"type":"command","command":"python C:/Tools/FpsLint/fps/fpslint.py --hook && other"},
            {"type":"command","command":"node C:/home/.tokentracker/bin/notify.cjs --source=claude"}]}]}}"#).unwrap();
        let c=Checks::parse(Path::new("C:/home"),&cfg);
        assert!(c.guard.is_some() && c.doctor.is_none());
        assert_eq!(c.lint.unwrap(),PathBuf::from("C:/Tools/FpsLint/fps/fpslint.py"));
    }
}
