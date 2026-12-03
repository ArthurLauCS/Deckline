; Deckline 安装包（Inno Setup 6）。用 scripts\installer.ps1 构建：它先编译，再传入版本号。
; 按当前用户安装到 %LOCALAPPDATA%\Programs\Deckline，不需要管理员权限：
;   {app}\Deckline.exe       主程序（编出来叫 deckline.exe）
;   {app}\bin\deckline.exe   命令行小程序（编出来叫 deckline-cli.exe）。和主程序同名只差大小写，Windows 不分大小写，所以单放一个目录；
;                            勾选「把 deckline 命令加入 PATH」时把这个目录加进当前用户的 PATH，PATH 里只有命令、没有主程序
; 「开机自启」只在第一次安装时问，默认勾选：勾了就写当前用户的启动项（值名 Deckline，和程序里的开关是同一个）。
; 问过就在 HKCU\Software\Deckline 记一笔，之后升级不再问、不碰启动项，用户在程序里的选择留着；
; 卸载时从 PATH 里拿掉 {app}\bin、删掉启动项和那一笔；数据目录 %APPDATA%\Deckline（设置、分组、简短名、隐藏、回收站、审计日志）留着，重装后照旧。

#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId=Deckline
AppName=Deckline
AppVersion={#Version}
AppVerName=Deckline {#Version}
AppPublisher=ArthurLau
AppPublisherURL=https://github.com/ArthurLauCS/Deckline
DefaultDirName={autopf}\Deckline
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; 只支持 Windows 11：平滑滚动用的合成器时钟 Windows 10 没有，程序启动不了
MinVersion=10.0.22000
OutputDir=..\target\installer
OutputBaseFilename=Deckline-Setup-{#Version}
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\Deckline.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UsePreviousLanguage=no
; 升级时结束正在运行的实例
CloseApplications=force
RestartApplications=no
; 改了 PATH：装完、卸完通知资源管理器重读环境变量（之后新开的程序才看得到）
ChangesEnvironment=yes

[Languages]
Name: "zh"; MessagesFile: "ChineseSimplified.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
zh.AddPath=把 deckline 命令加入 PATH（之后新开的终端里可用；Orca 要重启一次）
en.AddPath=Add the deckline command to PATH (new terminals only; restart Orca once)
zh.AutoStart=开机自动启动 Deckline
en.AutoStart=Start Deckline when I sign in

[Tasks]
Name: "path"; Description: "{cm:AddPath}"
Name: "autostart"; Description: "{cm:AutoStart}"; Check: AskAutoStart
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\target\release\deckline.exe"; DestDir: "{app}"; DestName: "Deckline.exe"; Flags: ignoreversion
Source: "..\target\release\deckline-cli.exe"; DestDir: "{app}\bin"; DestName: "deckline.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Deckline"; Filename: "{app}\Deckline.exe"
Name: "{autodesktop}\Deckline"; Filename: "{app}\Deckline.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Deckline.exe"; Description: "{cm:LaunchProgram,Deckline}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; 在删文件之前结束主程序和它的输入框小进程（同一个 exe）；命令行小程序同名，正在运行的也一起结束
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM deckline.exe"; Flags: runhidden waituntilterminated; RunOnceId: "Kill"

[Code]
const
  EnvKey = 'Environment';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  AskedKey = 'Software\Deckline';

{ 还没问过开机自启：第一次安装（或卸载后重装） }
function AskAutoStart: Boolean;
begin
  Result := not RegValueExists(HKCU, AskedKey, 'AutoStartAsked');
end;

{ PATH 里按分号分开的各项有没有 Dir（不分大小写） }
function PathHas(Paths, Dir: String): Boolean;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';') > 0;
end;

procedure AddPath(Dir: String);
var
  Paths: String;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Paths) then
    Paths := '';
  if PathHas(Paths, Dir) then
    Exit;
  if (Paths <> '') and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Paths + Dir);
end;

procedure RemovePath(Dir: String);
var
  Paths: String;
  P: Integer;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Paths) then
    Exit;
  Paths := ';' + Paths + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Paths));
  if P = 0 then
    Exit;
  { 删掉「;Dir」，再去掉头尾补上的分号 }
  Delete(Paths, P, Length(Dir) + 1);
  Paths := Copy(Paths, 2, Length(Paths) - 2);
  if Paths = '' then
    RegDeleteValue(HKCU, EnvKey, 'Path')
  else
    RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Paths);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('path') then
      AddPath(ExpandConstant('{app}\bin'))
    else
      RemovePath(ExpandConstant('{app}\bin'));
    if AskAutoStart then
    begin
      if WizardIsTaskSelected('autostart') then
        RegWriteStringValue(HKCU, RunKey, 'Deckline', '"' + ExpandConstant('{app}\Deckline.exe') + '"');
      RegWriteDWordValue(HKCU, AskedKey, 'AutoStartAsked', 1);
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemovePath(ExpandConstant('{app}\bin'));
    RegDeleteValue(HKCU, RunKey, 'Deckline');
    RegDeleteKeyIncludingSubkeys(HKCU, AskedKey);
  end;
end;
