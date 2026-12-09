Ledgeline, portable edition
===========================

This folder is a complete copy of Ledgeline that installs nothing:

  ledgeline.exe           Ledgeline
  ledgeline-invoicer.exe  Ledgeline Invoicer
  ledgeline-reporter.exe  Ledgeline Reporter
  hledger.exe             hledger, which Ledgeline uses for imports and
                          Reporter for its reports
  data\                   settings, recent files and caches for all three apps

Run ledgeline.exe, ledgeline-invoicer.exe or ledgeline-reporter.exe from here. Keep the folder
somewhere you can write to (a USB stick, Documents, Desktop), not under
Program Files, or the apps can't save their settings.

Moving to another PC: take the whole folder. Your settings and recent files
come with it, even if the USB stick gets a different drive letter.

What does NOT travel with the folder:

  * Bank-sync connections and AI keys. They are kept in Windows Credential
    Manager on each PC, never in a file, so set them up again on a new PC.
  * Your hledger.conf, if you have one. Ledgeline reads it from your Windows
    profile, as hledger itself does.
  * Your journals, unless you keep them in this folder or on the same stick.

Windows marks files that came from a downloaded zip, so SmartScreen asks
about each app the first time it runs ("Windows protected your PC": More
info, then Run anyway). To avoid that, right-click the zip, choose
Properties, tick Unblock, and unzip it again.

All three apps need the Microsoft Edge WebView2 Runtime. Windows 11 includes it;
on Windows 10 the app offers Microsoft's download page if it's missing.

Prefer a normal install instead? Delete the data folder and the apps keep
their settings in your Windows profile, like the MSI installers do.

Documentation: https://zmre.github.io/ledgeline/
