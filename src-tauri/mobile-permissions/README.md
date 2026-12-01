# Mobile permission notes

- **Android**: merge `AndroidManifest.xml` into `gen/android/app/src/main/AndroidManifest.xml` after `npm run tauri android init`. `CAMERA` is required because the scan flow opens the system camera through a `capture` file input; wry requests it at runtime on the first scan. `VIBRATE` covers result haptics. Autofocus/flash are optional features so older devices still install. Portrait is locked via `android:screenOrientation="portrait"`.
- **iOS**: merge `Info.plist` into `gen/ios/App/App/Info.plist` after `npm run tauri ios init`. `NSCameraUsageDescription` is mandatory. Haptics need no entitlement. Portrait is the only supported orientation.
- **Runtime capability grants** live in `src-tauri/capabilities/default.json` (`core:default`, vibrate/notification haptics, and store get/set/save/load). There is no camera plugin capability: capture goes through the WebView file picker.
- Camera permission is requested from the user gesture (tapping Scan), not on app launch.
