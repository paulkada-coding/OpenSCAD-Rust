; Inno Setup script for PromptSCAD (per-user, no administrator rights).
; Build locally from the repository root:
;   iscc /DAppVersion=0.1.0 installer\PromptSCAD.iss
; Override BinaryDir when testing binaries from another folder:
;   iscc /DAppVersion=0.1.0 /DBinaryDir=..\target\debug installer\PromptSCAD.iss

#define MyAppName "PromptSCAD"
#define MyAppExeName MyAppName + ".exe"
; Name of the app up to version 0.4.0: an update removes what had this name.
#define OldAppName "OpenSCAD-Rust"
#define MyAppPublisher "PromptSCAD Contributors"
#define MyAppURL "https://github.com/paulkada-coding/PromptSCAD"

#ifndef AppVersion
  #define AppVersion "0.5.0"
#endif

#ifndef BinaryDir
  #define BinaryDir "..\target\release"
#endif

[Setup]
; Fixed GUID: never change this across versions so updates upgrade in place
; (also in the folder of the old name, where the uninstaller is).
AppId={{C12A00F1-4BAF-4AF5-8AC1-EAFA2BA5E4E1}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\{#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
LicenseFile=..\LICENSE
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no
ChangesAssociations=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\out
OutputBaseFilename={#MyAppName}-{#AppVersion}-setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate_scad"; Description: "Associate .scad files with {#MyAppName}"; GroupDescription: "File associations:"; Flags: unchecked

[InstallDelete]
Type: files; Name: "{app}\{#OldAppName}.exe"
Type: files; Name: "{autoprograms}\{#OldAppName}.lnk"
Type: files; Name: "{autodesktop}\{#OldAppName}.lnk"

[Files]
Source: "{#BinaryDir}\app.exe"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "{#BinaryDir}\scadr.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Per-user (.scad) association in HKCU only (no administrator rights needed).
Root: HKCU; Subkey: "Software\Classes\.scad"; ValueType: string; ValueName: ""; ValueData: "{#MyAppName}.scad"; Flags: uninsdeletevalue; Tasks: associate_scad
Root: HKCU; Subkey: "Software\Classes\{#MyAppName}.scad"; ValueType: string; ValueName: ""; ValueData: "OpenSCAD Source File"; Flags: uninsdeletekey; Tasks: associate_scad
Root: HKCU; Subkey: "Software\Classes\{#MyAppName}.scad\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate_scad
Root: HKCU; Subkey: "Software\Classes\{#MyAppName}.scad\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate_scad
; Windows may remember the old type as the user's choice for .scad files: where it exists, it opens the new app.
Root: HKCU; Subkey: "Software\Classes\{#OldAppName}.scad\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Check: OldTypeExists
Root: HKCU; Subkey: "Software\Classes\{#OldAppName}.scad\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Check: OldTypeExists

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\{#MyAppExeName}"; Flags: nowait; Check: ShouldRelaunch

[Code]
const
  SYNCHRONIZE = $00100000;
  WAIT_SECONDS = 30;

function OpenProcess(DesiredAccess: Cardinal; InheritHandle: Boolean; ProcessId: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

{ /WAITPID=<pid>: the app that started this update quits right after; wait
  for it (at most WAIT_SECONDS) before files are replaced, so it is not
  reported as "in use". Other running copies are closed politely by
  CloseApplications, never forced: they may hold unsaved work. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Pid: Cardinal;
  Handle: THandle;
begin
  Result := '';
  Pid := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Pid = 0 then
    Exit;
  Handle := OpenProcess(SYNCHRONIZE, False, Pid);
  if Handle <> 0 then
  begin
    WaitForSingleObject(Handle, WAIT_SECONDS * 1000);
    CloseHandle(Handle);
  end;
end;

function OldTypeExists: Boolean;
begin
  Result := RegKeyExists(HKCU, 'Software\Classes\{#OldAppName}.scad');
end;

function ShouldRelaunch: Boolean;
var
  I: Integer;
begin
  Result := False;
  if not WizardSilent then
    Exit;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), '/RELAUNCH') = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;
