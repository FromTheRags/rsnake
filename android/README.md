# rsnake for Android

Android app running the unmodified `rsnake` executable in the terminal of
[Termux](https://github.com/termux/termux-app) (`terminal-view`).

## How it works

- `cargoBuild` (in [app/build.gradle.kts](app/build.gradle.kts)) compiles `rsnake` with `cargo-ndk` for `arm64-v8a`,
  `armeabi-v7a` and `x86_64`, and packages it as `librsnake.so`: Android only lets an app execute the files of its native
  library directory.
- [MainActivity.kt](app/src/main/kotlin/io/github/fromtherags/rsnake/MainActivity.kt) starts it in a `TerminalView`. Swipes and
  on-screen keys send the same sequences as a keyboard.
- The text size adapts to show at least 78 columns, the width of the "Game over" screen.
- The game is frozen (`SIGSTOP`) as soon as the app leaves the foreground, and resumed (`SIGCONT`) afterwards.
- High scores and presets are in `files/game`, the private storage of the app. The presets of `Best_configurations` are copied
  there on first launch.
- The version comes from `Cargo.toml`: `0.4.5` gives the `versionCode` 40500.

`libtermux.so` is rebuilt from [app/src/main/jni](app/src/main/jni) (sources of Termux `v0.119.0-beta.3`, Apache 2.0 license),
as the one of the published AAR is aligned on 4 KB while Google Play requires 16 KB.
[check_page_size.py](check_page_size.py) checks that ours is the one packaged. The Termux AARs, published on JitPack, are
pinned by checksum in `gradle/verification-metadata.xml`. To change their version: edit `app/build.gradle.kts`, copy `termux.c`
again from the same tag, then run `gradlew --write-verification-metadata sha256 :app:assembleDebug`.

Known limitation: the Termux terminal displays on one column the emojis followed by a variation selector (❤️, ❄️, ⚙️, ℹ️),
while the game reserves two for them. They look narrow. Other emojis are not affected.

## Build

Requires Rust, `cargo install cargo-ndk --locked`, a JDK 17 or later, and the Android SDK 36 with the NDK version given in
`app/build.gradle.kts`. Then:

```powershell
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
.\gradlew.bat :app:installDebug
```

Or open the `android` folder in a recent version of Android Studio.

## Continuous integration

[android.yml](../.github/workflows/android.yml):

- on each push or PR: lint, and a debug APK available in the workflow artifacts;
- on each `v*` tag: signed APK attached to the GitHub release, and signed AAB sent to Google Play (except for `beta` tags);
- on each `android-test*` tag: same build, available in the workflow artifacts but published nowhere. Other workflows ignore it.

Without the configuration described below, a tag builds the app but publishes nothing.

## Publish on Google Play

### 1. Create the developer account

Sign up on <https://play.google.com/console/signup>: US$25 once, an ID document, and the verification of an Android device with
the Play Console mobile app. A **personal** account must run a closed test, with at least 12 testers opted in for 14 days in a
row, before it can publish in production.

### 2. Create the upload key

Only once. Choose a password when `keytool` asks for it:

```powershell
keytool -genkeypair -keystore "$HOME\rsnake-upload.jks" -alias upload -keyalg RSA -keysize 4096 -validity 10000
```

Keep a copy of the file and of the password in a password manager, **never in the repository**. Google holds the final signing
key (Play App Signing), so a lost upload key can be replaced on request.

### 3. Configure GitHub

In *Settings > Environments*, create the `google_play` environment, restrict its deployments to `v*` and `android-test*` tags, then add the secrets:

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("$HOME\rsnake-upload.jks")) | gh secret set ANDROID_KEYSTORE_BASE64 --env google_play
```

```powershell
gh secret set ANDROID_KEYSTORE_PASSWORD --env google_play
```

### 4. First upload, by hand

1. Push an `android-test*` tag, then download `rsnake-android-release` from the artifacts of the workflow.
2. In Play Console, *Create app* (game, free).
3. Fill in the store listing and the app content with [play/listing.md](play/listing.md). The privacy policy is
   [PRIVACY.md](PRIVACY.md); its address only works once the file is on `main`.
4. Upload `rsnake-android.aab` in *Testing > Internal testing*, and install the game from the test link.

### 5. Automate the next uploads

1. In [Google Cloud](https://console.cloud.google.com/), create a project, enable the *Google Play Android Developer API*, then
   create a service account and a JSON key.
2. In Play Console, *Users and permissions*, invite the address of the service account with the right to release to testing
   tracks (and to production if wanted), for this app only.
3. Save the key, then delete the local file:

   ```powershell
   Get-Content key.json -Raw | gh secret set PLAY_SERVICE_ACCOUNT_JSON --env google_play
   ```

4. Choose the track, `alpha` being the closed test:

   ```powershell
   gh variable set PLAY_TRACK --env google_play --body alpha
   ```

   Releases arrive as drafts, to be confirmed in Play Console. Once Google has approved the app,
   `gh variable set PLAY_STATUS --env google_play --body completed` publishes them directly on this track.

### 6. Go to production

Personal account: recruit 12 testers or more in the closed test, keep them opted in for 14 days, then *Apply for production* from
the dashboard. Google usually answers within 7 days. Then promote the release in Play Console, or set `PLAY_TRACK` to
`production`.

Google Play refuses a `versionCode` it has already seen: to upload the same version of rsnake again, build with
`-PbuildNumber=1` (up to 99).
