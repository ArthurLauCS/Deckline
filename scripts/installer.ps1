# 打工作台安装包到 target\installer，需要 Inno Setup 6。
$root = "$PSScriptRoot\.."
$out = "$root\target\installer"
Remove-Item -Recurse -Force $out -ErrorAction SilentlyContinue
cargo build --release --manifest-path "$root\Cargo.toml" --bin deckline-workbench --bin deckline-host
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
& $iscc /Q "/DVersion=$version" "$root\installer\deckline.iss"
exit $LASTEXITCODE
