; Inno Setup Skript fuer Oxyd (Windows x64)
; Aufruf in CI: iscc /DAppVersion=0.2.0 /DStageDir=..\stage /DOutDir=..\dist scripts\oxyd.iss

#ifndef AppVersion
  #define AppVersion "0.2.0"
#endif
#ifndef StageDir
  #define StageDir "..\stage"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif

[Setup]
AppId={{8D6B4A2F-5E19-4C7A-9F31-7A2E9C4D1B80}
AppName=Oxyd
AppVersion={#AppVersion}
AppVerName=Oxyd {#AppVersion}
AppPublisher=Dominik (domi7602)
AppPublisherURL=https://github.com/domi7602/oxyd
AppSupportURL=https://github.com/domi7602/oxyd/issues
AppUpdatesURL=https://github.com/domi7602/oxyd/releases
DefaultDirName={autopf}\Oxyd
DefaultGroupName=Oxyd
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutDir}
OutputBaseFilename=oxyd_{#AppVersion}_win64_setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile={#StageDir}\LICENSE
UninstallDisplayIcon={app}\oxyd.exe
CloseApplications=yes

[Languages]
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Oxyd"; Filename: "{app}\oxyd.exe"
Name: "{group}\Oxyd deinstallieren"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Oxyd"; Filename: "{app}\oxyd.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\oxyd.exe"; Description: "{cm:LaunchProgram,Oxyd}"; Flags: nowait postinstall skipifsilent
