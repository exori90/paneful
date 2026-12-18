; The installer, built by tools/Publish.ps1, which passes Version and Bin (the
; folder with paneful.exe).
;
; Installs for the current user only, in %LOCALAPPDATA%\Programs\Paneful: no
; administrator needed, and the tray app and its startup entry belong to that user.

#define Name "Paneful"
#define Exe "paneful.exe"
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
#define UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\{BC5BB442-0A5C-40FE-8479-126D46F27830}_is1"

[Setup]
AppId={{BC5BB442-0A5C-40FE-8479-126D46F27830}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=Gustav Sivander
VersionInfoVersion={#Version}
DefaultDirName={autopf}\{#Name}
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\{#Exe}
OutputDir=..\target\dist
OutputBaseFilename=paneful-setup-{#Version}
SolidCompression=yes
; Done below: Paneful is stopped before the files are replaced.
CloseApplications=no

[Tasks]
; Only asked the first time: after that the choice is made in the app's settings,
; and an update leaves it alone.
Name: background; Description: "Run in the background and start with Windows (for hotkeys and a preset at startup)"; Check: FirstInstall

[Files]
Source: "{#Bin}\{#Exe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Exe}"

[Registry]
; The app writes this value itself; removed with the app.
Root: HKCU; Subkey: "{#RunKey}"; ValueType: none; ValueName: "{#Name}"; Flags: uninsdeletevalue dontcreatekey

[Run]
; Turns the setting on, writes the startup entry and starts the tray app.
Filename: "{app}\{#Exe}"; Parameters: "background on"; Flags: runhidden nowait; Tasks: background
; After an update: start the tray app again. It quits at once if the setting is off.
Filename: "{app}\{#Exe}"; Parameters: "--background"; Flags: nowait; Check: not FirstInstall
Filename: "{app}\{#Exe}"; Description: "Open {#Name}"; Flags: postinstall nowait skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM {#Exe}"; Flags: runhidden; RunOnceId: "StopPaneful"

[Code]
var
  Installed: Boolean;

function InitializeSetup: Boolean;
begin
  Installed := RegKeyExists(HKCU, '{#UninstallKey}');
  Result := True;
end;

function FirstInstall: Boolean;
begin
  Result := not Installed;
end;

{ Paneful keeps nothing in memory that matters: presets are saved as they change,
  so stopping it is safe. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM {#Exe}', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(300); { the exe file is free a moment later }
  Result := '';
end;

{ A startup entry made by a copy elsewhere, such as a build in target\release,
  now starts the installed one. }
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and RegValueExists(HKCU, '{#RunKey}', '{#Name}') then
    RegWriteStringValue(HKCU, '{#RunKey}', '{#Name}', '"' + ExpandConstant('{app}\{#Exe}') + '" --background --startup');
end;
