[Setup]
AppId=CentrePC.ushiiiro
AppName=Centre PC
AppVersion={#AppVersion}
AppPublisher=ushiiiro
DefaultDirName={localappdata}\Programs\Centre PC
DefaultGroupName=Centre PC
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
OutputBaseFilename=Centre-PC-Setup
UninstallDisplayIcon={app}\desktop-app.exe
CloseApplications=yes
RestartApplications=no
WizardStyle=modern

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Files]
Source: "..\target\release\desktop-app.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Centre PC"; Filename: "{app}\desktop-app.exe"

[Run]
Filename: "{app}\desktop-app.exe"; Description: "Ouvrir Centre PC"; Flags: nowait postinstall skipifsilent
