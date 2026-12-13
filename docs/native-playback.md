# Playback in the Zak Radio Android app

Radio, Library and Reader share one HTML audio element. The standalone Zak Radio
Android app (`com.zakstak.radio`) loads the site in a WebView. The app provides
`window.ZakstakNativeBridge` to the main frame at `https://music.home.zakstak.com`.

`browser/src/native.rs` reports playback over that bridge so the app can run a
foreground media service, show a media notification and hold a partial wake lock
while the phone is locked. The WebView retains audio focus. Browsers without the
bridge use the Media Session API when available.

## Messages

All messages are JSON with `schema: "zakstak.native.v1"`.

| Direction   | `type`          | Fields                                                          | Meaning                                                                              |
| ----------- | --------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| page → host | `hello`         | `product`                                                       | Sent once at load to request capabilities.                                           |
| host → page | `capabilities`  | `mediaBuffering`, `foregroundMediaPreparation`, `mediaSkipNext` | Optional features this host supports.                                                |
| page → host | `media`         | `state`, `title`, `subtitle`, `canSkipNext`                     | `playing`, `buffering`, `paused` or `none`. Deduplicated.                            |
| page → host | `media.prepare` | `requestId`, `title`, `subtitle`                                | Ask the host to start foreground protection before audio starts.                     |
| host → page | `media.ready`   | `requestId`, `ready`                                            | Preparation result. The page waits at most 5.5 seconds, then treats it as not ready. |

Native transport controls arrive as a `zakstak-native-media-command` window
event with `detail.command` set to `play`, `pause`, `stop` or `nexttrack`.

If Play comes before the app replies with `capabilities`, the page waits up to
one second for the reply, once per page load. The page sends `media.prepare`
only when the app advertises `foregroundMediaPreparation`. Without
`mediaBuffering`, it reports `buffering` as `paused`.

## Next on Android

Start playback on the phone. Android Auto and the notification shade control
the same media session. The app advertises Next when the page sends
`canSkipNext: true`. Older app versions ignore the extra field. The updated app
keeps Next hidden when an older page omits it.

- **Radio** skips the song for everyone on the station. Listeners without
  control of that station cannot skip.
- **Library** advances the private preview in the current results.
- **Reader** advances to the next narrated segment, skipping text without audio.

The page checks the current player and permissions again on each command.
Changing a Library filter or losing station access can remove Next while the
same track continues playing.

## Playback rules

- **Buffering is active.** Radio reports `playing` only after the element's
  `playing` event. Track ends, source swaps and `waiting` report `buffering`, so
  a locked phone keeps foreground protection between tracks. Reader does the
  same between segments: when it claims the next segment and will start it once
  it loads, it reports `buffering`. At the end of an item it reports `paused`.
- **Prepare before play.** Before starting a paused element, `player::play()`
  waits for `media.ready`. It checks again that the play is still wanted when
  the reply arrives. A rejected or timed-out preparation leaves Radio paused.
- **Explicit Pause wins.** `player::pause()` cancels an in-flight play. It also
  cancels a start that Reader deferred until the next segment's metadata loads.
- **Old starts cannot change a new start.** After Pause, an owner or source
  change, or another Play, a late result from the old `play()` cannot suspend
  Radio, clear Reader's pending resume, or report the old start as successful.
- **Interruptions stick.** A pause the app didn't request, such as an
  audio-focus loss, suspends Radio, and station updates don't resume it. If
  Chromium resumes the element itself when a transient focus loss ends, Radio
  follows the station again.
- **Stop is silent.** Native Stop clears whichever owner holds the element.
  Reader saves its position first. Later station updates don't reclaim the
  element for Radio until the listener presses Play, in the page or through the
  native controls.
- **Errors aren't playing.** A media error can stop audio without a pause event,
  so the page reports it as `paused`, or as `buffering` while Radio recovers.

The app limits how long continuous buffering keeps its foreground service
active. Playback stops if the WebView process dies.

## Device checks

The Chromium test simulates the app's bridge. To check locked-phone playback,
start a song in the Zak Radio Android app, lock the phone and let the station
advance. Check that the notification follows the new song and that Pause, Play
and Stop control playback. Try Next from both Android Auto and the notification
shade. Check that it disappears on a listen-only station and on the last
narrated segment of a Reader item.
