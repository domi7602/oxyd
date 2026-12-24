; Inno Setup Skript fuer Oxyd (Windows x64)
; Aufruf: scripts\build-installer.ps1 -StageDir <stage> -OutDir <dist> -AppVersion <version> [-Test]

#ifndef AppVersion
  #error AppVersion muss als Compiler-Define übergeben werden
#endif
#ifndef StageDir
  #define StageDir "..\stage"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif
#ifndef AppId
  #define AppId "{{8D6B4A2F-5E19-4C7A-9F31-7A2E9C4D1B80}}"
#endif
#ifdef TestMode
  #define AppName "Oxyd Installer Test"
  #define AppGroup "Oxyd Installer Test"
#else
  #define AppName "Oxyd"
  #define AppGroup "Oxyd"
#endif

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName=Oxyd {#AppVersion}
AppPublisher=Dominik (domi7602)
AppPublisherURL=https://github.com/domi7602/oxyd
AppSupportURL=https://github.com/domi7602/oxyd/issues
AppUpdatesURL=https://github.com/domi7602/oxyd/releases
DefaultDirName={localappdata}\Programs\Oxyd
UsePreviousAppDir=yes
DefaultGroupName={#AppGroup}
PrivilegesRequired=lowest
DisableDirPage=auto
UsePreviousTasks=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutDir}
OutputBaseFilename=oxyd_{#AppVersion}_win64_setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile={#StageDir}\LICENSE
SetupIconFile={#StageDir}\oxyd.ico
UninstallDisplayIcon={app}\oxyd.ico
CloseApplications=yes
CloseApplicationsFilter=oxyd.exe,oxyd-cli.exe,bootstrap.exe,bootstrapc.exe,oxyd_helper.exe

[Languages]
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "startmenuicons"; Description: "Startmenü-Verknüpfungen erstellen"; GroupDescription: "Verknüpfungen"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: checkedonce

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion notimestamp recursesubdirs createallsubdirs

[InstallDelete]
Type: filesandordirs; Name: "{app}\bootstrap.exe"
Type: filesandordirs; Name: "{app}\bootstrapc.exe"
Type: filesandordirs; Name: "{app}\oxyd_helper.exe"

[Icons]
Name: "{group}\Oxyd"; Filename: "{app}\oxyd.exe"; IconFilename: "{app}\oxyd.ico"; WorkingDir: "{app}"; Tasks: startmenuicons
Name: "{group}\Oxyd deinstallieren"; Filename: "{uninstallexe}"; IconFilename: "{app}\oxyd.ico"; WorkingDir: "{app}"; Tasks: startmenuicons
Name: "{autodesktop}\Oxyd"; Filename: "{app}\oxyd.exe"; IconFilename: "{app}\oxyd.ico"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\oxyd.exe"; Description: "{cm:LaunchProgram,Oxyd}"; Flags: nowait postinstall skipifsilent
