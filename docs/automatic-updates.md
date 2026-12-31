# Automatic updates

In **Version Management → Automatic updates**, enable the feature, select **Application**,
**Core**, or both, and save. It is off by default.

The application checks for new versions while running and downloads them using the
selected source. Verified downloads are kept across restarts and installed on the
next launch, before local services start. Changing the source or proxy
invalidates the download. Closing the application cancels unfinished downloads.

Only newer versions are installed. Core updates run first. Starting a manual update
cancels any background check or unfinished download and waits for cleanup.
Updates already saved to disk remain queued. Installing a core manually clears
the previous core update, even if the newly installed core fails to restart.
If cleanup fails, the application reports the error and ignores the old queue.
An installation already in progress cannot be interrupted. Automatic checks resume
on their normal schedule. Application updates preserve the running core
on Windows and macOS. If installation fails or rolls back, use **Clear failures
and retry** before attempting the same version again.
