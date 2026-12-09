# How notifications work

Efficiency Bar reads other apps' notifications from Windows' own notification
database, `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`.
That's a file in your own profile, opened read-only, so there's nothing to
set up: no Developer Mode, no package registration, no permission prompt.

The database holds each notification's full content, including the picture
it shows. For browser notifications that picture is the icon of the site
that sent it (Facebook, Gmail, …), so Efficiency Bar shows that instead of
the browser's icon.

Versions before 0.2.0 needed Developer Mode and a registered package instead.
`install.ps1` removes that old registration; you can turn Developer Mode back
off if you only had it on for Efficiency Bar.

## Tips

- **Avoid double pop-ups:** in Settings → System → Notifications, turn off
  *Show notification banners* for an app (e.g. your browser). Its
  notifications still reach the notification center, and therefore
  Efficiency Bar, but Windows no longer shows its own banner.
- **Browser notifications** reach Efficiency Bar when the browser uses
  Windows' native notifications (the default in Chrome, Edge and Brave).
