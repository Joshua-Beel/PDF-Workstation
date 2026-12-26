; Puts the app in the "Open with" list for PDF files, for the current user only, and takes it out again.
; It never writes the default value of .pdf, UserChoice or AllowSilentDefaultTakeOver: which app opens a PDF stays the user's choice.
; Key names are written out, so that an empty variable can never widen a deletion.

!macro OPEN_WITH_TELL_WINDOWS
  ; SHCNE_ASSOCCHANGED, SHCNF_IDLIST
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

; On every install and update, so that the path stays right.
!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\local.pdfworkstation.desktop.pdf" "" "PDF document"
  WriteRegStr HKCU "Software\Classes\local.pdfworkstation.desktop.pdf\DefaultIcon" "" '"$INSTDIR\pdf-workstation.exe",0'
  WriteRegStr HKCU "Software\Classes\local.pdfworkstation.desktop.pdf\shell\open\command" "" '"$INSTDIR\pdf-workstation.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\.pdf\OpenWithProgids" "local.pdfworkstation.desktop.pdf" ""
  !insertmacro OPEN_WITH_TELL_WINDOWS
!macroend

; After the files are gone: a cancelled uninstall leaves the entries. Another install folder keeps its own.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ReadRegStr $R0 HKCU "Software\Classes\local.pdfworkstation.desktop.pdf\shell\open\command" ""
    ${If} $R0 == '"$INSTDIR\pdf-workstation.exe" "%1"'
      DeleteRegKey HKCU "Software\Classes\local.pdfworkstation.desktop.pdf"
      DeleteRegValue HKCU "Software\Classes\.pdf\OpenWithProgids" "local.pdfworkstation.desktop.pdf"
      !insertmacro OPEN_WITH_TELL_WINDOWS
    ${EndIf}
  ${EndIf}
!macroend
