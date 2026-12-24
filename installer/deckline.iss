; Deckline 工作台安装包，用 scripts\installer.ps1 构建。
; 卸载后会话和设置留在 %LOCALAPPDATA%\Deckline\Workbench。

#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId=Deckline
AppName=Deckline Workbench
AppVersion={#Version}
AppVerName=Deckline Workbench {#Version}
AppPublisher=ArthurLau
AppPublisherURL=https://github.com/ArthurLauCS/Deckline
DefaultDirName={autopf}\Deckline
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
OutputDir=..\target\installer
OutputBaseFilename=Deckline-Workbench-Setup-{#Version}
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\deckline-workbench.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UsePreviousLanguage=no
CloseApplications=force
RestartApplications=no
ChangesEnvironment=yes

[Languages]
Name: "zh"; MessagesFile: "ChineseSimplified.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

; 清理旧版安装的侧边栏和命令行
[InstallDelete]
Type: files; Name: "{app}\Deckline.exe"
Type: files; Name: "{app}\bin\deckline.exe"
Type: dirifempty; Name: "{app}\bin"
Type: files; Name: "{autoprograms}\Deckline.lnk"
Type: files; Name: "{autodesktop}\Deckline.lnk"

[Files]
Source: "..\target\release\deckline-workbench.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\deckline-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Deckline Workbench"; Filename: "{app}\deckline-workbench.exe"
Name: "{autodesktop}\Deckline Workbench"; Filename: "{app}\deckline-workbench.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\deckline-workbench.exe"; Description: "{cm:LaunchProgram,Deckline Workbench}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; 只结束从安装目录启动的程序
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -Command ""Get-Process deckline-workbench,deckline-host -ErrorAction SilentlyContinue | Where-Object Path -like '{app}\*' | Stop-Process -Force"""; Flags: runhidden waituntilterminated; RunOnceId: "Kill"

[Code]
const
  EnvKey = 'Environment';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  OldKey = 'Software\Deckline';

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
  Delete(Paths, P, Length(Dir) + 1);
  Paths := Copy(Paths, 2, Length(Paths) - 2);
  if Paths = '' then
    RegDeleteValue(HKCU, EnvKey, 'Path')
  else
    RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Paths);
end;

{ 清理旧版写的 PATH、启动项和安装记录 }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Command: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  RemovePath(ExpandConstant('{app}\bin'));
  if RegQueryStringValue(HKCU, RunKey, 'Deckline', Command) and
    (Pos(Uppercase(ExpandConstant('{app}\Deckline.exe')), Uppercase(Command)) > 0) then
    RegDeleteValue(HKCU, RunKey, 'Deckline');
  RegDeleteValue(HKCU, OldKey, 'AutoStartAsked');
  RegDeleteKeyIfEmpty(HKCU, OldKey);
end;
