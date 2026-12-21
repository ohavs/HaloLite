; Inno Setup script for HaloLite. Built in CI: iscc /DAppVersion=x.y.z installer\HaloLite.iss
; Per-user install (no administrator rights), Start menu entry, optional autostart and
; desktop shortcut, and an uninstaller listed in Windows "Installed apps".

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{7B1E4C3A-5D2F-4A8B-9C61-2E7F0D4B8A15}
AppName=HaloLite
AppVersion={#AppVersion}
AppVerName=HaloLite {#AppVersion}
AppPublisher=ohavs
AppPublisherURL=https://github.com/ohavs/HaloLite
AppSupportURL=https://github.com/ohavs/HaloLite/issues
AppUpdatesURL=https://github.com/ohavs/HaloLite/releases
DefaultDirName={localappdata}\Programs\HaloLite
DefaultGroupName=HaloLite
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputBaseFilename=HaloLite-Setup
SetupIconFile=..\assets\halolite.ico
UninstallDisplayIcon={app}\HaloLite.exe
UninstallDisplayName=HaloLite
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "hebrew"; MessagesFile: "compiler:Languages\Hebrew.isl"

[CustomMessages]
english.AutoStart=Start HaloLite when Windows starts
hebrew.AutoStart=הפעל את HaloLite עם עליית Windows
english.Launch=Start HaloLite now
hebrew.Launch=הפעל את HaloLite עכשיו

[Tasks]
Name: "autostart"; Description: "{cm:AutoStart}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\dist\HaloLite.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\HaloLite"; Filename: "{app}\HaloLite.exe"
Name: "{autodesktop}\HaloLite"; Filename: "{app}\HaloLite.exe"; Tasks: desktopicon

[Registry]
; Same value the app's own "Start with Windows" menu item uses.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "HaloLite"; ValueData: """{app}\HaloLite.exe"" --background"; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\HaloLite.exe"; Description: "{cm:Launch}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/f /im HaloLite.exe"; Flags: runhidden; RunOnceId: "StopHaloLite"

[UninstallDelete]
Type: files; Name: "{app}\HaloLite.exe.old"
Type: files; Name: "{app}\HaloLite.exe.new"

[Code]
// A running copy (tray apps have no window to close) is stopped before files are replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im HaloLite.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(500);
  Result := '';
end;
