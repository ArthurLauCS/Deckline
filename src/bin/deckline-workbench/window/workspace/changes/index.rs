//! 仅响应用户在工作区改动面板的明确操作。按单个文件确认，不支持目录或丢弃工作区内容。
use super::*;
use crate::language::tr;

pub(super) fn eligible(file:&File)->bool {
    !file.path.is_empty() && !file.path.contains([':', '\0','\r','\n']) && !file.path.ends_with(['/', '\\']) &&
        Path::new(&file.path).components().all(|part|matches!(part,std::path::Component::Normal(_))) &&
        matches!(file.kind,"已暂存"|"未暂存"|"未跟踪")
}

// 确认改为面板内的主题弹层，键盘和鼠标都由面板处理。
pub(super) fn confirm(hwnd:HWND) {
    access(|m|if m.hwnd==hwnd { m.open_stage(); });
    unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
}

pub(super) fn apply(root:&Path,file:&File,change:&data::Change,expected:&[String])->std::result::Result<(),&'static str> {
    use std::os::windows::fs::MetadataExt;
    let changed=tr("文件或状态已变，请刷新后再确认","File changed. Refresh and confirm again.");
    if !eligible(file) || expected.is_empty() { return Err(changed) }
    let mut paths=vec![file.path.as_str()];
    if let Some(old)=change.from.as_deref() {
        if change.code!='R' || !eligible(&File {path:old.into(),kind:file.kind}) { return Err(changed) }
        paths.push(old);
    }
    for name in &paths {
        let mut path=root.to_owned();
        for part in Path::new(name) {
            path.push(part);
            match path.symlink_metadata() {
                Ok(meta) if meta.file_attributes()&0x400!=0=>return Err(changed),
                Err(e) if e.kind()!=std::io::ErrorKind::NotFound=>return Err(changed),
                _=>{}
            }
        }
        if path.is_dir() { return Err(changed) }
    }
    let mut status=vec!["status","--porcelain=v1","-z","--find-renames","--untracked-files=all","--"];
    status.extend(&paths);
    let (files,states)=data::status(&data::git(root,&status,false)?)?;
    if !files.iter().eq([file]) || !states.iter().eq([change]) ||
        !data::read(root,file,change.from.as_deref())?.iter().map(|l|&l.text).eq(expected) { return Err(changed) }
    let mut args=if file.kind=="已暂存" { vec!["restore","--staged","--"] } else { vec!["add","--"] };
    args.extend(paths);
    data::git(root,&args,false).map_err(|_|tr("暂存区更新失败，工作区内容已保留","Index update failed. Working tree kept."))?;
    Ok(())
}

#[test]
fn accepts_only_single_workspace_files() {
    for path in ["","../outside","a/../b","C:/test","/abs","dir/","name\nother"] {
        assert!(!eligible(&File { kind:"未暂存",path:path.into() }));
    }
    assert!(!eligible(&File { kind:"本轮",path:"demo".into() }));
    assert!(eligible(&File { kind:"已暂存",path:"目录/a b.rs".into() }));
}
