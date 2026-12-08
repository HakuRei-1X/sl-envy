param([string]$Destination = (Join-Path $PSScriptRoot '..\target\release\foreground-ai'))
$ErrorActionPreference = 'Stop'
$out = [IO.Directory]::CreateDirectory($Destination).FullName
$sdk = [IO.Directory]::CreateDirectory((Join-Path $PSScriptRoot '..\target\gameplay-sdk')).FullName
function Get-VerifiedFile($url, $path, $sha) {
    if ((Test-Path -LiteralPath $path) -and (Get-FileHash -LiteralPath $path).Hash -eq $sha) { return }
    Invoke-WebRequest -UseBasicParsing $url -OutFile "$path.part"
    if ((Get-FileHash -LiteralPath "$path.part").Hash -ne $sha) { throw "Download mismatch for $url" }
    Move-Item -LiteralPath "$path.part" -Destination $path -Force
}
$base = 'https://huggingface.co/Xenova/clipseg-rd64-refined/resolve/924dc94f85f58739f353f94258b33bc47eae4862'
Get-VerifiedFile "$base/onnx/model_quantized.onnx" "$out\clipseg.onnx" '049010B152839F339D6115E668D560860D0031F7B750B24828C07167BA68812A'
Get-VerifiedFile 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.20.1/microsoft.ml.onnxruntime.1.20.1.nupkg' "$sdk\runtime.zip" '9C32108E9A1C78B090A95C2A219F244DD5F067D4CAF68FB0F967103F3F20839C'
Expand-Archive -LiteralPath "$sdk\runtime.zip" -DestinationPath "$sdk\pkg" -Force
if (!(Get-Command cl.exe -ErrorAction SilentlyContinue)) {
    $finder = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = & $finder -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64'
}
& cl.exe /nologo /EHsc /MT /std:c++17 /O2 "/I$sdk\pkg\build\native\include" "$PSScriptRoot\gameplay_matte.cpp" "/Fo:$sdk\gameplay.obj" "/Fe:$out\gameplay-matte.exe" /link "$sdk\pkg\runtimes\win-x64\native\onnxruntime.lib"
if ($LASTEXITCODE -ne 0) { throw 'Gameplay model helper build failed' }
Copy-Item "$sdk\pkg\runtimes\win-x64\native\onnxruntime.dll" $out
Copy-Item "$sdk\pkg\LICENSE" "$out\ONNX-Runtime-LICENSE.txt"
Copy-Item "$sdk\pkg\ThirdPartyNotices.txt" "$out\ONNX-Runtime-ThirdParty.txt"
Copy-Item "$PSScriptRoot\gameplay-model-credits.txt" "$out\Credits.txt"
Invoke-WebRequest -UseBasicParsing 'https://www.apache.org/licenses/LICENSE-2.0.txt' -OutFile "$out\CLIPSeg-LICENSE.txt"
