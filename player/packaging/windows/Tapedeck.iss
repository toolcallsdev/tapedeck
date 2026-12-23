; The Windows installer: a per-user install (no admin rights, no UAC prompt) of the files the zip carries, in
; %LOCALAPPDATA%\Programs\Tapedeck, with a Start menu shortcut and an optional desktop one. Built in CI
; (.github/workflows/desktop.yml) with Inno Setup 6:
;
;   iscc /DAppVersion=<version> /DSourceDir=<folder with tapedeck-player.exe and resources\> /DOutputDir=<folder> Tapedeck.iss
;
; The folder keeps the zip's layout (tapedeck-player.exe + resources\), so the app's self-updater (update.rs) finds
; and replaces it the same way. Uninstalling removes the app, the shortcuts, the tapedeck:// link handler and the
; background server (the Scheduled Task and %LOCALAPPDATA%\Tapedeck, through the app's own --remove-server). It
; keeps the music folder, the library database and the sign-in tokens (~\.local\share\tapedeck, ~\.config\tapedeck).

#ifndef AppVersion
  #error Pass /DAppVersion=<version>
#endif
#ifndef SourceDir
  #error Pass /DSourceDir=<folder with tapedeck-player.exe and resources\>
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
; Never change AppId: an upgrade and the uninstaller find the install by it.
AppId={{CAB939F6-30EE-4A73-9F7F-AA549F269A08}
AppName=Tapedeck
AppVersion={#AppVersion}
AppVerName=Tapedeck {#AppVersion}
AppPublisher=Tapedeck
AppPublisherURL=https://gettapedeck.pages.dev/
AppSupportURL=https://github.com/toolcallsdev/tapedeck/issues
; Per user: {autopf} is %LOCALAPPDATA%\Programs, a folder the app can write when it updates itself.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Tapedeck
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=Tapedeck-Setup-{#AppVersion}-windows-x86_64
UninstallDisplayName=Tapedeck
UninstallDisplayIcon={app}\tapedeck-player.exe
; The server runtime inside is already a .tar.gz; packing it harder only slows the build.
Compression=lzma2/fast
SolidCompression=no
WizardStyle=modern
; The running app holds this mutex (main.rs): setup and the uninstaller ask to close it first, so no file is in use.
AppMutex=TapedeckPlayer
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\tapedeck-player.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\resources\*"; DestDir: "{app}\resources"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Tapedeck"; Filename: "{app}\tapedeck-player.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Tapedeck"; Filename: "{app}\tapedeck-player.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
; The tapedeck:// link handler, the same values the app writes at every start (deeplink.rs), so uninstalling
; removes it.
Root: HKCU; Subkey: "Software\Classes\tapedeck"; ValueType: string; ValueName: ""; ValueData: "URL:Tapedeck"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\tapedeck"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\tapedeck\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\tapedeck-player.exe"" --url ""%1"""

[Run]
Filename: "{app}\tapedeck-player.exe"; Description: "Launch Tapedeck"; Flags: postinstall nowait skipifsilent

[UninstallRun]
; Stops and removes the background server the app set up, keeping the user's data; --quiet prints instead of
; showing a dialog, and logoutput puts what it prints in the uninstall log (/LOG).
Filename: "{app}\tapedeck-player.exe"; Parameters: "--remove-server --quiet"; Flags: runhidden waituntilterminated logoutput; RunOnceId: "RemoveServer"

[UninstallDelete]
; What the app's self-updater (update.rs) leaves between an update and the next launch.
Type: files; Name: "{app}\tapedeck-player.exe.previous"
Type: files; Name: "{app}\tapedeck-player.exe.new"
Type: filesandordirs; Name: "{app}\resources.previous"
Type: filesandordirs; Name: "{app}.new"
