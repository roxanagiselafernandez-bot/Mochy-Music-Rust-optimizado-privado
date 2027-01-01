// the few things android only offers to java: the keyboard, file pickers, the clipboard, links and installing an update
package com.mochy.rust;

import android.Manifest;
import android.app.Activity;
import android.app.NativeActivity;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.graphics.Color;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;

public class MochyActivity extends NativeActivity {
    // the numbers src/android.rs reads
    static final int INSETS = 1, TYPED = 2, MEDIA = 3, PICKED = 4, PROBLEM = 5, KEYBOARD_GONE = 6;
    private static final String INSTALL_ACTION = "com.mochy.rust.INSTALL";
    private static final int PICK_FILES = 1, PICK_FOLDER = 2;

    static {
        System.loadLibrary("mochy_native");
    }

    // hands something to the rust side, see src/android.rs
    static native void event(int kind, String text, int value);

    private Typing typing;
    private boolean keyboardSeen;
    private WifiManager.MulticastLock multicast;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().setStatusBarColor(Color.TRANSPARENT);
        getWindow().setNavigationBarColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= 29) getWindow().setNavigationBarContrastEnforced(false);
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams at = getWindow().getAttributes();
            at.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(at);
        }
        View root = getWindow().getDecorView();
        root.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        typing = new Typing(this);
        addContentView(typing, new FrameLayout.LayoutParams(1, 1, Gravity.TOP | Gravity.START));
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            sendInsets(insets);
            return view.onApplyWindowInsets(insets);
        });
        List<String> wanted = new ArrayList<>();
        if (Build.VERSION.SDK_INT >= 33) {
            wanted.add(Manifest.permission.POST_NOTIFICATIONS);
            wanted.add(Manifest.permission.READ_MEDIA_AUDIO);
        } else {
            wanted.add(Manifest.permission.READ_EXTERNAL_STORAGE);
            if (Build.VERSION.SDK_INT <= 29) wanted.add(Manifest.permission.WRITE_EXTERNAL_STORAGE);
        }
        wanted.removeIf(p -> checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED);
        if (!wanted.isEmpty()) requestPermissions(wanted.toArray(new String[0]), 0);
        // phones drop the announcements other devices make on the wi-fi unless an app asks for them
        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        if (wifi != null) {
            multicast = wifi.createMulticastLock("mochy");
            multicast.setReferenceCounted(false);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (multicast != null) multicast.acquire();
    }

    @Override
    protected void onPause() {
        if (multicast != null) multicast.release();
        super.onPause();
    }

    // the rust event loop can only be made once per process, so a closed app goes all the way and the next start is a clean one
    @Override
    protected void onDestroy() {
        stopService(new Intent(this, PlayService.class));
        android.os.Process.killProcess(android.os.Process.myPid());
    }

    private void sendInsets(WindowInsets insets) {
        int left, top, right, bottom;
        boolean keyboard;
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            left = bars.left;
            top = bars.top;
            right = bars.right;
            bottom = bars.bottom;
            keyboard = insets.isVisible(WindowInsets.Type.ime());
        } else {
            left = insets.getStableInsetLeft();
            top = insets.getStableInsetTop();
            right = insets.getStableInsetRight();
            bottom = insets.getStableInsetBottom();
            keyboard = insets.getSystemWindowInsetBottom() > bottom;
        }
        event(INSETS, left + "," + top + "," + right + "," + bottom, 0);
        if (keyboardSeen && !keyboard) event(KEYBOARD_GONE, "", 0);
        keyboardSeen = keyboard;
    }

    // ---- asked for from rust, on its own thread ----

    void keyboard(boolean show) {
        runOnUiThread(() -> {
            InputMethodManager input = (InputMethodManager) getSystemService(INPUT_METHOD_SERVICE);
            if (show) {
                typing.refill();
                typing.requestFocus();
                input.restartInput(typing);
                input.showSoftInput(typing, 0);
            } else {
                input.hideSoftInputFromWindow(typing.getWindowToken(), 0);
                typing.clearFocus();
            }
        });
    }

    void leave() {
        runOnUiThread(() -> moveTaskToBack(true));
    }

    void copy(String text) {
        ((ClipboardManager) getSystemService(CLIPBOARD_SERVICE)).setPrimaryClip(ClipData.newPlainText("Mochy", text));
    }

    String paste() {
        ClipData clip = ((ClipboardManager) getSystemService(CLIPBOARD_SERVICE)).getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return "";
        CharSequence text = clip.getItemAt(0).coerceToText(this);
        return text == null ? "" : text.toString();
    }

    void open(String url) {
        startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
    }

    void pick(boolean folder, boolean many) {
        runOnUiThread(() -> {
            Intent ask;
            if (folder) {
                ask = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
            } else {
                // csv and song files come with all sorts of types, so every file shows and the app reads what it can
                ask = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*");
                ask.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, many);
            }
            try {
                startActivityForResult(ask, folder ? PICK_FOLDER : PICK_FILES);
            } catch (RuntimeException e) {
                event(PICKED, "", 0);
            }
        });
    }

    void install(String path) {
        new Thread(() -> {
            try {
                PackageInstaller installer = getPackageManager().getPackageInstaller();
                PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                // only ever this same app, never whatever else a download could hold
                params.setAppPackageName(getPackageName());
                try (PackageInstaller.Session session = installer.openSession(installer.createSession(params))) {
                    File file = new File(path);
                    try (InputStream in = new FileInputStream(file); OutputStream out = session.openWrite("mochy", 0, file.length())) {
                        pour(in, out);
                        session.fsync(out);
                    }
                    int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
                    Intent back = new Intent(this, MochyActivity.class).setAction(INSTALL_ACTION);
                    session.commit(PendingIntent.getActivity(this, 0, back, flags).getIntentSender());
                }
            } catch (IOException | RuntimeException e) {
                event(PROBLEM, String.valueOf(e.getMessage()), 0);
            }
        }).start();
    }

    void media(String title, String artist, String album, String cover, long duration) {
        PlayService.track(title, artist, album, cover, duration);
    }

    // 0 stopped, 1 paused, 2 playing
    void playback(int state, long position) {
        PlayService.playback(getApplicationContext(), state, position);
    }

    // ---- answers from the system ----

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (!INSTALL_ACTION.equals(intent.getAction())) return;
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirm != null) startActivity(confirm);
        } else if (status != PackageInstaller.STATUS_SUCCESS && status != PackageInstaller.STATUS_FAILURE_ABORTED) {
            event(PROBLEM, String.valueOf(intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)), 0);
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != PICK_FILES && request != PICK_FOLDER) return;
        if (result != Activity.RESULT_OK || data == null) {
            event(PICKED, "", 0);
            return;
        }
        if (request == PICK_FOLDER) {
            event(PICKED, folderPath(data.getData()), 0);
            return;
        }
        List<Uri> files = new ArrayList<>();
        if (data.getClipData() != null) {
            for (int i = 0; i < data.getClipData().getItemCount(); i++) files.add(data.getClipData().getItemAt(i).getUri());
        } else if (data.getData() != null) {
            files.add(data.getData());
        }
        new Thread(() -> {
            StringBuilder paths = new StringBuilder();
            for (Uri uri : files) {
                String path = keep(uri);
                if (path != null) paths.append(paths.length() > 0 ? "\n" : "").append(path);
            }
            event(PICKED, paths.toString(), 0);
        }).start();
    }

    // the picker gives a link only java can read, so the file is copied to where rust can open it
    private String keep(Uri uri) {
        String name = "file";
        try (Cursor c = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) name = new File(c.getString(0)).getName().replace('\n', ' ');
        } catch (RuntimeException e) {
            // the name is a nicety, the file still opens without it
        }
        File dir = new File(getFilesDir(), "picked");
        dir.mkdirs();
        File to = new File(dir, name);
        try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = new FileOutputStream(to)) {
            if (in == null) return null;
            pour(in, out);
            return to.getPath();
        } catch (IOException | RuntimeException e) {
            return null;
        }
    }

    // only folders in the phone's own storage have a path rust can walk
    private static String folderPath(Uri tree) {
        if (tree == null) return "";
        String id = DocumentsContract.getTreeDocumentId(tree);
        if (!id.startsWith("primary:")) return "";
        return new File(Environment.getExternalStorageDirectory(), id.substring("primary:".length())).getPath();
    }

    private static void pour(InputStream in, OutputStream out) throws IOException {
        byte[] part = new byte[1 << 16];
        for (int n; (n = in.read(part)) > 0; ) out.write(part, 0, n);
    }

    // an unseen text box the keyboard types into; what changes in it goes to rust as letters, \b for each one taken back and \n for enter
    private static class Typing extends EditText {
        // spaces standing in for the text already in the field, so there's always something for the keyboard to delete
        private static final String FILL = "                                        ";
        private String before = FILL;
        private boolean filling;

        Typing(Context context) {
            super(context);
            setInputType(InputType.TYPE_CLASS_TEXT);
            setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
            setAlpha(0f);
            setBackground(null);
            setOnEditorActionListener((view, action, key) -> {
                if (key == null || key.getAction() == KeyEvent.ACTION_DOWN) event(TYPED, "\n", 0);
                return true;
            });
            addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) {}
                @Override public void onTextChanged(CharSequence s, int a, int b, int c) {}
                @Override public void afterTextChanged(Editable s) { changed(s.toString()); }
            });
            refill();
        }

        void refill() {
            filling = true;
            before = FILL;
            setText(FILL);
            Selection.setSelection(getText(), FILL.length());
            filling = false;
        }

        private void changed(String now) {
            if (filling) return;
            int same = 0, most = Math.min(before.length(), now.length());
            while (same < most && before.charAt(same) == now.charAt(same)) same++;
            // never split a letter made of two halves, like an emoji
            if (same > 0 && Character.isHighSurrogate(before.charAt(same - 1))) same--;
            StringBuilder typed = new StringBuilder();
            for (int i = before.codePointCount(same, before.length()); i > 0; i--) typed.append('\b');
            typed.append(now.substring(same).replace("\b", ""));
            before = now;
            if (typed.length() > 0) event(TYPED, typed.toString(), 0);
            if (now.length() < 10) post(this::startOver);
        }

        private void startOver() {
            refill();
            ((InputMethodManager) getContext().getSystemService(INPUT_METHOD_SERVICE)).restartInput(this);
        }

        // some keyboards send a key press for delete and enter, which would skip this box and go straight to the window
        @Override
        public InputConnection onCreateInputConnection(EditorInfo info) {
            InputConnection to = super.onCreateInputConnection(info);
            return to == null ? null : new InputConnectionWrapper(to, true) {
                @Override
                public boolean sendKeyEvent(KeyEvent key) {
                    boolean down = key.getAction() == KeyEvent.ACTION_DOWN;
                    if (key.getKeyCode() == KeyEvent.KEYCODE_DEL) return !down || deleteSurroundingText(1, 0);
                    if (key.getKeyCode() == KeyEvent.KEYCODE_ENTER) {
                        if (down) event(TYPED, "\n", 0);
                        return true;
                    }
                    return super.sendKeyEvent(key);
                }
            };
        }
    }
}
