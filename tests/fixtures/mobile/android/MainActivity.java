// The Android side of the fixture app: the same screens and texts as ios/App.swift.
package dev.laravelbrowser.fixture;

import android.app.Activity;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import org.json.JSONObject;

public class MainActivity extends Activity {
  static final String API = "http://localhost:9898";

  private LinearLayout uploadScreen;
  private ScrollView invoicesScreen;
  private Button newTab;
  private Button invoicesTab;
  private TextView status;

  @Override
  protected void onCreate(Bundle state) {
    super.onCreate(state);
    uploadScreen = column();
    invoicesScreen = new ScrollView(this);

    EditText name = tagged(new EditText(this), "name");
    name.setHint("File name");
    name.setSingleLine();
    name.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
    Button upload = tagged(button("Upload invoice"), "upload");
    upload.setEnabled(false);
    upload.setOnClickListener(view -> upload(name.getText().toString()));
    name.addTextChangedListener(new TextWatcher() {
      public void beforeTextChanged(CharSequence text, int start, int count, int after) {}

      public void onTextChanged(CharSequence text, int start, int before, int count) {}

      public void afterTextChanged(Editable text) {
        upload.setEnabled(text.length() > 0);
      }
    });
    status = tagged(text("Ready"), "status");
    uploadScreen.addView(name);
    uploadScreen.addView(upload);
    uploadScreen.addView(status);
    uploadScreen.addView(tagged(text("Last: " + saved("preference")), "last"));
    uploadScreen.addView(tagged(text("Secret: " + saved("file")), "secret"));

    LinearLayout rows = column();
    for (int number = 1; number <= 40; number++) {
      rows.addView(invoice(rows, number));
    }
    invoicesScreen.addView(rows);

    LinearLayout tabs = new LinearLayout(this);
    newTab = button("New");
    newTab.setOnClickListener(view -> show(uploadScreen));
    invoicesTab = button("Invoices");
    invoicesTab.setOnClickListener(view -> show(invoicesScreen));
    tabs.addView(newTab);
    tabs.addView(invoicesTab);

    LinearLayout whole = column();
    whole.setFitsSystemWindows(true);
    whole.addView(tabs);
    whole.addView(uploadScreen);
    whole.addView(invoicesScreen);
    setContentView(whole);
    show(uploadScreen);
  }

  private void show(View screen) {
    uploadScreen.setVisibility(screen == uploadScreen ? View.VISIBLE : View.GONE);
    invoicesScreen.setVisibility(screen == invoicesScreen ? View.VISIBLE : View.GONE);
    newTab.setSelected(screen == uploadScreen);
    invoicesTab.setSelected(screen == invoicesScreen);
  }

  private View invoice(LinearLayout rows, int number) {
    LinearLayout row = tagged(new LinearLayout(this), "invoice-" + number);
    row.addView(text("INV-" + number));
    row.addView(text(number + ",50\u00a0€"));
    Button delete = button("Delete");
    delete.setOnClickListener(view -> rows.removeView(row));
    row.addView(delete);
    return row;
  }

  private void upload(String name) {
    status.setText("Uploading");
    new Thread(() -> {
      String result;
      try {
        JSONObject upload = new JSONObject(
            send("POST", API + "/api/uploads", json("name", name), "application/json"));
        send("PUT", upload.getString("url"), "invoice " + name, "application/pdf");
        result = send("POST", API + "/api/invoices", json("path", upload.getString("path")),
            "application/json");
        getPreferences(MODE_PRIVATE).edit().putString("last", name).commit();
        Files.write(file(), name.getBytes(StandardCharsets.UTF_8));
      } catch (Exception error) {
        result = "Failed: " + error;
      }
      String shown = result;
      runOnUiThread(() -> status.setText(shown));
    }).start();
  }

  private static String json(String key, String value) throws Exception {
    return new JSONObject().put(key, value).toString();
  }

  private static String send(String method, String url, String body, String type)
      throws IOException {
    HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
    connection.setRequestMethod(method);
    connection.setRequestProperty("Content-Type", type);
    connection.setRequestProperty("Accept", "application/json");
    connection.setDoOutput(true);
    connection.getOutputStream().write(body.getBytes(StandardCharsets.UTF_8));
    int code = connection.getResponseCode();
    if (code < 200 || code > 299) {
      throw new IOException(method + " " + new URL(url).getPath() + " answered " + code);
    }
    return new String(connection.getInputStream().readAllBytes(), StandardCharsets.UTF_8);
  }

  private Path file() {
    return getFilesDir().toPath().resolve("last");
  }

  private String saved(String where) {
    if (where.equals("preference")) {
      return getPreferences(MODE_PRIVATE).getString("last", "none");
    }
    try {
      return new String(Files.readAllBytes(file()), StandardCharsets.UTF_8);
    } catch (IOException missing) {
      return "none";
    }
  }

  private LinearLayout column() {
    LinearLayout column = new LinearLayout(this);
    column.setOrientation(LinearLayout.VERTICAL);
    return column;
  }

  private TextView text(String text) {
    TextView view = new TextView(this);
    view.setText(text);
    view.setPadding(20, 20, 20, 20);
    return view;
  }

  private Button button(String text) {
    Button button = new Button(this);
    button.setText(text);
    button.setAllCaps(false);
    return button;
  }

  /** Names the view the way React Native does with a testID. */
  private static <V extends View> V tagged(V view, String id) {
    view.setAccessibilityDelegate(new View.AccessibilityDelegate() {
      @Override
      public void onInitializeAccessibilityNodeInfo(View host, AccessibilityNodeInfo info) {
        super.onInitializeAccessibilityNodeInfo(host, info);
        info.setViewIdResourceName(id);
      }
    });
    return view;
  }
}
