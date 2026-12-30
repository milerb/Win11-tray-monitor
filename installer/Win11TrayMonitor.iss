; Win11 Tray Monitor - one-click installer (Inno Setup 6.3+ / 7.x)
;
; Installs the standard-user app plus the PawnIO kernel driver (silently, when
; the driver is not already present) and optionally launches the app at the end.
; Setup itself requests admin to install to Program Files and register the
; kernel driver; the installed app runs non-elevated (asInvoker) and only uses
; PawnIO CPU temp/power when the user launches it as Administrator.
; Build through scripts\build-installer.ps1, which stages the release exe with
; an embedded asInvoker manifest first.

#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif

#define MyAppName "Win11 Tray Monitor"
#define MyAppPublisher "Win11 Tray Monitor"
#define MyAppExeName "win11-tray-monitor.exe"

[Setup]
AppId={{D4B2C3A1-7E95-4F6B-9C1E-2B8A6F3D5C07}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
; Elevation is needed only to write to {autopf} and install/remove the PawnIO driver.
; AppMutex matches the named mutex held by the running app so setup can detect it.
PrivilegesRequired=admin
AppMutex=Local\Win11TrayMonitorMutex
CloseApplications=yes
RestartApplications=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
OutputDir=..\dist
OutputBaseFilename=Win11TrayMonitor-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\logo.ico
; HKCU is used intentionally to delete the app's own AutoStart value on uninstall.
UsedUserAreasWarning=no
SetupLogging=yes
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={app}\logo.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Standard-user release executable, staged by scripts\build-installer.ps1 with
; app.manifest embedded (asInvoker).
Source: "..\dist\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; App icon used by Start Menu / Desktop shortcuts and Add/Remove Programs.
Source: "..\assets\logo.ico"; DestDir: "{app}"; Flags: ignoreversion
; Extracted to {tmp} when PrepareToInstall needs to run the driver setup, and
; installed to {app} so the uninstaller can remove the driver later.
Source: "..\redist\PawnIO_setup.exe"; DestDir: "{tmp}"; Flags: dontcopy
Source: "..\redist\PawnIO_setup.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\redist\COPYING.PawnIO.Modules.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\redist\COPYING.PawnIO.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\logo.ico"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\logo.ico"; Tasks: desktopicon

[Run]
; Launch as the original non-elevated user so the app does not inherit setup's admin token.
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Registry]
; Remove the app's AutoStart entry (created by the app itself) on uninstall.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "win11-tray-monitor"; Flags: uninsdeletevalue

[UninstallRun]
; Kill the app first so every PawnIO device handle is released before the driver
; is uninstalled. [UninstallRun] executes before any installed files are removed.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM Win11-tray-monitor.exe /T"; Flags: runhidden waituntilterminated; RunOnceId: "KillWin11TrayMonitor"
; Silently uninstall the PawnIO driver and its kernel service.
Filename: "{commonpf}\PawnIO\uninstall.exe"; Parameters: "-uninstall -silent"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "UninstallPawnIO"
; Fallback for non-default PawnIO install locations: the bundled setup reads
; InstallLocation from the uninstall registry key.
Filename: "{app}\PawnIO_setup.exe"; Parameters: "-uninstall -silent"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "UninstallPawnIOBundled"
; Fallback: stop and delete the kernel service if the uninstaller left it behind.
Filename: "{sys}\sc.exe"; Parameters: "stop PawnIO"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "StopPawnIOService"
Filename: "{sys}\sc.exe"; Parameters: "delete PawnIO"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "DeletePawnIOService"

[UninstallDelete]
; Configuration stays in %APPDATA%\win11-tray-monitor so settings survive uninstall.
Type: filesandordirs; Name: "{app}\licenses"

[Code]
function PawnIOInstalled(): Boolean;
begin
  { PawnIO_setup.exe is a 32-bit installer, so on 64-bit Windows its uninstall
    key may live under WOW6432Node even though its files go to Program Files. }
  Result :=
    RegKeyExists(HKLM, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO') or
    RegKeyExists(HKLM, 'Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO') or
    FileExists(ExpandConstant('{commonpf}\PawnIO\PawnIOLib.dll'));
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
  SetupExe: String;
begin
  Result := '';
  NeedsRestart := False;

  if PawnIOInstalled() then
  begin
    Log('PawnIO driver is already installed; skipping bundled driver setup.');
    Exit;
  end;

  ExtractTemporaryFile('PawnIO_setup.exe');
  SetupExe := ExpandConstant('{tmp}\PawnIO_setup.exe');
  if not FileExists(SetupExe) then
  begin
    Result := 'Could not extract the bundled PawnIO driver installer.';
    Exit;
  end;

  { Verify the bundled PawnIO setup binary before executing it with admin rights. }
  if Lowercase(GetSHA256OfFile(SetupExe)) <> '1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032' then
  begin
    Result := 'Bundled PawnIO driver installer failed SHA-256 verification.';
    Exit;
  end;

  Log('Installing PawnIO driver silently...');
  if not Exec(SetupExe, '-install -silent', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    Result := Format('Could not launch the bundled PawnIO driver installer (error %d: %s).', [ResultCode, SysErrorMessage(ResultCode)]);
    Exit;
  end;

  Log(Format('PawnIO setup exited with code %d.', [ResultCode]));
  if (ResultCode <> 0) and (ResultCode <> 3010) and (ResultCode <> 1641) then
  begin
    Result := Format('PawnIO driver installation failed (exit code %d). ' +
      'Run redist\PawnIO_setup.exe -install manually and retry.', [ResultCode]);
  end;
end;
