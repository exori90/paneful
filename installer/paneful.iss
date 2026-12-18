; The installer, built by tools/Publish.ps1, which passes Version, Bin (the folder
; with the signed paneful.exe) and the "sign" tool.
;
; Program Files is required: Windows gives uiAccess (moving windows of programs
; that run as administrator) only to signed programs there. The tray app and its
; startup entry still belong to the user who installs.

#define Name "Paneful"
#define Exe "paneful.exe"
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
#define Host "com.paneful.tabs"
#define UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\{BC5BB442-0A5C-40FE-8479-126D46F27830}_is1"

[Setup]
AppId={{BC5BB442-0A5C-40FE-8479-126D46F27830}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=Gustav Sivander
VersionInfoVersion={#Version}
DefaultDirName={autopf}\{#Name}
; Do not stay in the old per-user folder.
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=admin
; The Run value belongs to the user who installs, like in the app itself.
UsedUserAreasWarning=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\{#Exe}
OutputDir=..\target\dist
OutputBaseFilename=paneful-setup-{#Version}
SolidCompression=yes
SignTool=sign
SignedUninstaller=yes
; Done below: Paneful is stopped before the files are replaced.
CloseApplications=no

[Tasks]
; Only asked the first time: after that the choice is made in the app's settings,
; and an update leaves it alone.
Name: background; Description: "Run in the background and start with Windows (for hotkeys and a preset at startup)"; Check: FirstInstall

[Files]
Source: "{#Bin}\{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
; The browser extension, which the user loads once, and the helper it talks to.
Source: "{#Bin}\paneful-tabs.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Host}.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\extension\*"; DestDir: "{app}\chrome-extension"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Exe}"

[Registry]
; The app writes this value itself; removed with the app.
Root: HKCU; Subkey: "{#RunKey}"; ValueType: none; ValueName: "{#Name}"; Flags: uninsdeletevalue dontcreatekey

; Where each browser finds the extension's helper.
Root: HKCU; Subkey: "Software\Google\Chrome\NativeMessagingHosts\{#Host}"; ValueType: string; ValueData: "{app}\{#Host}.json"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Microsoft\Edge\NativeMessagingHosts\{#Host}"; ValueType: string; ValueData: "{app}\{#Host}.json"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\{#Host}"; ValueType: string; ValueData: "{app}\{#Host}.json"; Flags: uninsdeletekey

[Run]
; As the user, not as the administrator who installs. shellexec: a uiAccess exe
; can only be started through the shell.
; Turns the setting on, writes the startup entry and starts the tray app.
Filename: "{app}\{#Exe}"; Parameters: "background on"; Flags: shellexec runasoriginaluser runhidden nowait; Tasks: background
; After an update: start the tray app again. It quits at once if the setting is off.
Filename: "{app}\{#Exe}"; Parameters: "--background"; Flags: shellexec runasoriginaluser nowait; Check: not FirstInstall
Filename: "{app}\{#Exe}"; Description: "Open {#Name}"; Flags: shellexec runasoriginaluser postinstall nowait skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM {#Exe}"; Flags: runhidden; RunOnceId: "StopPaneful"

[Code]
var
  Installed, PerUser, Starts: Boolean;

function InitializeSetup: Boolean;
begin
  { Up to 0.1 Paneful installed for the current user only. }
  PerUser := RegKeyExists(HKCU, '{#UninstallKey}');
  Installed := PerUser or RegKeyExists(HKLM, '{#UninstallKey}');
  Starts := RegValueExists(HKCU, '{#RunKey}', '{#Name}');
  Result := True;
end;

function FirstInstall: Boolean;
begin
  Result := not Installed;
end;

{ Paneful keeps nothing in memory that matters: presets are saved as they change,
  so stopping it is safe. A per-user copy from version 0.1 is removed; presets
  stay, they are in %APPDATA%. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Uninstaller: String;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM {#Exe}', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(300); { the exe file is free a moment later }
  if PerUser and RegQueryStringValue(HKCU, '{#UninstallKey}', 'UninstallString', Uninstaller) then
    Exec(RemoveQuotes(Uninstaller), '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;

{ A startup entry made by an earlier copy (removed above, or a build in
  target\release) now starts the installed one. }
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and (Starts or RegValueExists(HKCU, '{#RunKey}', '{#Name}')) then
    RegWriteStringValue(HKCU, '{#RunKey}', '{#Name}', '"' + ExpandConstant('{app}\{#Exe}') + '" --background --startup');
end;
