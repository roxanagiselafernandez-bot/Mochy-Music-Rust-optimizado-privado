// keeps the music going with the app out of sight, and shows it in the notification, on the lock screen and to headphones
package com.mochy.rust;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;

public class PlayService extends Service {
    // the numbers src/android.rs reads
    private static final int PLAY = 0, PAUSE = 1, TOGGLE = 2, NEXT = 3, PREVIOUS = 4, STOP = 5, SEEK = 6;
    private static final String CHANNEL = "playing";
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    // only touched on the main thread
    private static PlayService running;
    private static boolean starting;
    private static String title = "", artist = "", album = "", cover = "";
    private static long duration, position;
    private static int state;
    private static Bitmap picture;

    private MediaSession session;
    private AudioManager audio;
    private AudioFocusRequest focus;
    private boolean hasFocus, resumeAfter;
    private int shownState = -1;
    private PowerManager.WakeLock awake;
    private WifiManager.WifiLock wifi;

    static void track(String t, String a, String al, String c, long d) {
        MAIN.post(() -> {
            title = t;
            artist = a;
            album = al;
            duration = d;
            if (!c.equals(cover)) {
                cover = c;
                picture = null;
                fetch(c);
            }
            if (running != null) running.show();
        });
    }

    static void playback(Context context, int s, long p) {
        MAIN.post(() -> {
            state = s;
            position = p;
            if (running != null) {
                running.update();
            } else if (s == 2 && !starting) {
                try {
                    starting = true;
                    context.startForegroundService(new Intent(context, PlayService.class));
                } catch (RuntimeException e) {
                    // android refuses this from the background; the next time it plays in sight it starts
                    starting = false;
                }
            }
        });
    }

    private static void fetch(String from) {
        if (from.isEmpty()) return;
        new Thread(() -> {
            Bitmap got = null;
            try {
                if (from.startsWith("http")) {
                    HttpURLConnection web = (HttpURLConnection) new URL(from).openConnection();
                    web.setConnectTimeout(10000);
                    web.setReadTimeout(15000);
                    try (InputStream in = web.getInputStream()) {
                        got = BitmapFactory.decodeStream(in);
                    } finally {
                        web.disconnect();
                    }
                } else {
                    got = BitmapFactory.decodeFile(from.startsWith("file://") ? from.substring(7) : from);
                }
            } catch (IOException | RuntimeException e) {
                // without a cover the notification still has its title and buttons
            }
            Bitmap ready = got;
            MAIN.post(() -> {
                if (ready == null || !from.equals(cover)) return;
                picture = ready;
                if (running != null) running.show();
            });
        }).start();
    }

    private static void tell(int command, long value) {
        MochyActivity.event(MochyActivity.MEDIA, String.valueOf(value), command);
    }

    private final BroadcastReceiver unplugged = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            tell(PAUSE, 0);
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        running = this;
        starting = false;
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Mochy", NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        session = new MediaSession(this, "Mochy");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { tell(PLAY, 0); }
            @Override public void onPause() { resumeAfter = false; tell(PAUSE, 0); }
            @Override public void onSkipToNext() { tell(NEXT, 0); }
            @Override public void onSkipToPrevious() { tell(PREVIOUS, 0); }
            @Override public void onStop() { tell(STOP, 0); }
            @Override public void onSeekTo(long at) { tell(SEEK, at); }
        });
        session.setSessionActivity(openApp());
        session.setActive(true);
        audio = getSystemService(AudioManager.class);
        AudioAttributes music = new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(music).setOnAudioFocusChangeListener(this::focusChanged, MAIN).build();
        awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "mochy:playing");
        awake.setReferenceCounted(false);
        wifi = ((WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE)).createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "mochy:playing");
        wifi.setReferenceCounted(false);
        IntentFilter noisy = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) registerReceiver(unplugged, noisy, RECEIVER_NOT_EXPORTED);
        else registerReceiver(unplugged, noisy);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        // android wants the notification up within seconds of the start, whatever the music did meanwhile
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        else startForeground(1, notification());
        if (intent != null && intent.hasExtra("command")) tell(intent.getIntExtra("command", TOGGLE), 0);
        show();
        update();
        return START_NOT_STICKY;
    }

    private void focusChanged(int change) {
        if (change == AudioManager.AUDIOFOCUS_GAIN) {
            hasFocus = true;
            if (resumeAfter) tell(PLAY, 0);
            resumeAfter = false;
        } else if (change == AudioManager.AUDIOFOCUS_LOSS) {
            hasFocus = false;
            resumeAfter = false;
            tell(PAUSE, 0);
        } else if (change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            // a call or a voice message, and the song comes back after it; a passing ping is turned down by android itself
            resumeAfter = state == 2;
            tell(PAUSE, 0);
        }
    }

    private void update() {
        if (state == 0) {
            stopSelf();
            return;
        }
        boolean playing = state == 2;
        if (playing) {
            if (!hasFocus) hasFocus = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
            awake.acquire();
            wifi.acquire();
        } else {
            awake.release();
            wifi.release();
        }
        long can = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SKIP_TO_NEXT
            | PlaybackState.ACTION_SKIP_TO_PREVIOUS | PlaybackState.ACTION_SEEK_TO | PlaybackState.ACTION_STOP;
        int shown = playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED;
        session.setPlaybackState(new PlaybackState.Builder().setActions(can).setState(shown, position, playing ? 1f : 0f).build());
        if (shownState != state) {
            shownState = state;
            getSystemService(NotificationManager.class).notify(1, notification());
        }
    }

    private void show() {
        MediaMetadata.Builder about = new MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
            .putString(MediaMetadata.METADATA_KEY_ALBUM, album)
            .putLong(MediaMetadata.METADATA_KEY_DURATION, duration);
        if (picture != null) about.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, picture);
        session.setMetadata(about.build());
        getSystemService(NotificationManager.class).notify(1, notification());
    }

    private PendingIntent openApp() {
        return PendingIntent.getActivity(this, 0, new Intent(this, MochyActivity.class), PendingIntent.FLAG_IMMUTABLE);
    }

    private Notification.Action button(int icon, String name, int command) {
        Intent ask = new Intent(this, PlayService.class).putExtra("command", command);
        PendingIntent go = PendingIntent.getService(this, 10 + command, ask, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Action.Builder(Icon.createWithResource("android", icon), name, go).build();
    }

    private Notification notification() {
        boolean playing = state == 2;
        return new Notification.Builder(this, CHANNEL)
            .setSmallIcon(Icon.createWithResource("android", android.R.drawable.ic_media_play))
            .setContentTitle(title)
            .setContentText(artist)
            .setLargeIcon(picture)
            .setContentIntent(openApp())
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOngoing(playing)
            .setShowWhen(false)
            .addAction(button(android.R.drawable.ic_media_previous, "Anterior", PREVIOUS))
            .addAction(playing ? button(android.R.drawable.ic_media_pause, "Pausa", PAUSE) : button(android.R.drawable.ic_media_play, "Reproducir", PLAY))
            .addAction(button(android.R.drawable.ic_media_next, "Siguiente", NEXT))
            .setStyle(new Notification.MediaStyle().setMediaSession(session.getSessionToken()).setShowActionsInCompactView(0, 1, 2))
            .build();
    }

    @Override
    public void onDestroy() {
        running = null;
        unregisterReceiver(unplugged);
        audio.abandonAudioFocusRequest(focus);
        awake.release();
        wifi.release();
        session.release();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
