# Pone "Mochy" en el menú Inicio, con su icono, para que aparezca al buscar con la tecla Windows.
# El acceso apunta al ejecutable compilado: cada `cargo build --release` lo deja actualizado solo.
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path (Join-Path $PSScriptRoot '..\native\target\release\mochy-native.exe')).Path
$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Mochy.lnk'
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
$s.TargetPath = $exe
$s.WorkingDirectory = Split-Path $exe
$s.IconLocation = "$exe,0"
$s.Description = 'Mochy Music'
$s.Save()
Get-StartApps -Name 'Mochy' | Format-List
Write-Output "Listo: $lnk"
