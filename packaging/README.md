# Notifications setup (one time)

Windows only lets an app read other apps' notifications if it has a
**package identity** and you've **allowed notification access**. Efficiency Bar gets
that identity from a *sparse package*: a small manifest registered against
the `island.exe` you build, in place. Nothing is installed or copied.

Without this setup Efficiency Bar works normally; only notifications are off.

## Steps

1. **Turn on Developer Mode**: Settings → System → For developers →
   *Developer Mode* → On. (Needed because the package is registered unsigned.)
2. **Build and register**, from the project folder:
   ```powershell
   cargo build --release
   .\packaging\register.ps1
   ```
3. **Start Efficiency Bar**: `cargo run --release`. The first time, Windows asks
   whether Efficiency Bar may access your notifications. Choose **Allow**.

You can change your answer later in Settings → Privacy & security →
Notifications → *Allow apps to access your notifications*.

## Tips

- **Avoid double pop-ups:** in Settings → System → Notifications, turn off
  *Show notification banners* for an app (e.g. Chrome). Its notifications
  still reach the notification center, and therefore Efficiency Bar, but Windows no
  longer shows its own banner.
- **Browser notifications** reach Efficiency Bar when the browser uses Windows'
  native notifications (the default in Chrome and Edge).
- The registration points at `target\release`. Rebuilding is fine; moving the
  project folder means running `register.ps1` again.

## Undo

```powershell
.\packaging\register.ps1 -Unregister
```

Then turn Developer Mode back off if you like.
