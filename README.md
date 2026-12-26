# CoCoKey

A layer HUD for your QMK / VIA / Vial keyboard.

An always-on-top overlay that shows which layer your keyboard is on, what
every key does on that layer, and how to get to the other layers.

It reads the keymap straight from the keyboard, so there is nothing to
configure: plug in a Vial or VIA keyboard and the HUD draws it.

- **Live layer tracking** — follows `MO`, `TO`, `TG`, `OSL`, `TT`, `LT`, `DF`
  and tap dances by watching the switch matrix, or uses the exact state if the
  firmware reports it ([how](docs/firmware-layer-report.md)).
- **Real key positions** — Vial keyboards are drawn from the layout stored in
  their firmware. VIA keyboards (including ones set up with Remap) use VIA's
  public definition catalog, or a definition file you drop on the window.
- **Plain keyboards too** — when you type on an ordinary keyboard the HUD
  switches to a standard US or JIS layout (chosen in the settings) and shows
  Shift and held keys.
- **Macros** — shows what every macro does, on the keys and in a full list.
- **Tap dances and combos** (Vial) — tap dance keys say what tap, hold, double
  tap and tap then hold do (point at the key for all four; while you hold it,
  the top bar says what it can still do). Keys used by a combo carry its number
  in the corner, and the keys they combine with light up. The list button shows
  every tap dance and combo.
- **How to switch** — lists every key on the current layer that changes the
  layer, including each tap dance gesture (tap / hold / double tap).
- **Pressed keys** light up; keys that fall through to a lower layer are shown
  dimmed.
- **Mouse layers** — keyboards that jump to a mouse layer when their built-in
  trackball or trackpoint moves are followed too: Svalboard, Keyball, cocot,
  torabo-tsuki and mtk64erp. Where the keyboard ships with the feature off,
  switch it on for that keyboard in the menu.
- **When it cannot follow** (keyboard locked in Vial, paused, Vial open, not
  connected), the board is dimmed and says why in its middle.
- Resize by dragging any edge or corner, move by dragging the top bar,
  adjustable opacity, click-through mode, per-keyboard layer names.

## Download

Download `CoCoKey_<version>_x64-setup.exe` from the [Releases](../../releases)
page and run it. No administrator rights are needed; CoCoKey is installed for
your Windows user only.

To remove it, open **Settings → Apps** in Windows and uninstall **CoCoKey**.

## Requirements

- Windows 10 / 11
- For layer tracking: a keyboard running [Vial](https://get.vial.today/) or
  VIA firmware. VIA keyboards need a layout definition: it is downloaded from
  VIA's catalog by USB id, or you drop the keyboard's VIA JSON file (as
  distributed for VIA / Remap) onto the window. Firmware older than QMK 0.19
  is supported; its keycodes are translated.
- The keyboard must be **unlocked** in Vial for layer tracking by key presses
  (Vial blocks reading the switch matrix while locked). Keyboards built with
  `VIAL_INSECURE`, like the Svalboard, are always unlocked. Some keyboards lock
  again when they are plugged in again; the HUD then asks you to unlock it.

## Usage

Start CoCoKey and connect the keyboard; it is picked up automatically.

| Action | How |
|---|---|
| Move | drag the top bar |
| Resize | drag any edge or corner |
| Preview another layer | click its number in the top bar (click again or press Esc to go back) |
| Rename a layer | double-click the layer name |
| Macro list | `M` button |
| Tap dance and combo list | list button next to `M` (click a row to light its keys) |
| Keep on top | pin button |
| Add a VIA definition | drop the `.json` file on the window |
| Settings | `⋯` button |
| Dim the board and light up only the keys you press | **Highlight pressed keys** in the settings or the tray icon menu |
| Open CoCoKey when you sign in to Windows | **Start with Windows** in the settings (off at first) |
| Click-through, pause, reload, restart, quit | tray icon menu |

Vial and CoCoKey share the same USB interface, and every reply on it reaches
every program that has it open. CoCoKey therefore stops talking to the
keyboard (and lets go of it) within a fraction of a second after the Vial or
VIA desktop app starts, and reloads the keymap when it closes. If you use a web
configurator (Vial web, VIA web, Remap), choose **Pause** from the tray menu
before editing and **Resume** afterwards; browsers cannot be detected.

## Building

```sh
npm install
npm run tauri dev      # run in development mode
npm run tauri build    # create the installer
npm test               # frontend tests
cd src-tauri && cargo test
```

After changing dependencies, run `node tools/third-party-notices.mjs` to
update `THIRD-PARTY-NOTICES.txt` (a test fails until you do).

Requires Node.js 22 (22.23.4 or later) or 24 (24.22.1 or later), Rust 1.85+ and the
[Tauri prerequisites](https://tauri.app/start/prerequisites/).

## How it works

CoCoKey talks to the keyboard over the VIA raw HID interface
(usage page `0xFF60`):

1. reads the layer count, the keymap, the tap dance and combo tables and the tapping term;
2. downloads the keyboard definition that Vial stores in the firmware
   (matrix size and physical layout);
3. polls the switch matrix about 120 times a second and replays the layer
   keycodes with the same rules QMK/Vial use. While the keyboard's own
   trackball or trackpoint is moving, it polls about 25 times a second (at
   least about 13 times a second when the keyboard is slow to answer), so the
   keyboard is not kept busy answering; a key that sends input to the PC is
   read at once.

## Privacy

- Nothing is written to the keyboard.
- To tell which keyboard you typed on last, CoCoKey listens to raw keyboard
  input. It only keeps the set of keys that are held right now; nothing is
  recorded or saved.
- When it starts and once a day while it runs, CoCoKey asks
  `api.piftoworks.com` whether a newer version exists. The request carries only
  the CoCoKey version, the OS and the CPU type (for example `0.1.0`, `windows`,
  `x86_64`); nothing about your keyboard or what you type is sent. Turn
  **Check for updates** off in the settings to stop it. When a newer version
  is out, CoCoKey shows it once, in its window or as a Windows notification
  while the window is hidden; clicking it opens the download page. Nothing is
  downloaded or installed by itself.
- When a VIA keyboard's layout definition is not on the PC yet, CoCoKey
  downloads it from VIA's public catalog (`usevia.app`) by the keyboard's USB id.
- Nothing else is sent.

## Limitations

- Layer tracking by key presses is a replay. Combos, key overrides and custom
  firmware code that change layers are not seen. Use the firmware extension for
  exact tracking.
- On Vial and VIA keyboards, each key is labeled with the character it types
  when the Windows keyboard layout is set to US. CoCoKey does not read the
  Windows keyboard layout setting, so with another layout (such as JIS) some
  symbol keys type a different character than the label shows.
- Ordinary keyboards are drawn as US or JIS, whichever you choose in
  **Standard layout** in the settings (US at first). This does not follow the
  Windows setting either.

## License

CoCoKey is released under the [GNU General Public License v3.0](LICENSE).
The firmware add-on in [`firmware/`](firmware/) is released under the
[GNU General Public License v2.0 or later](firmware/LICENSE), the same terms as QMK,
so it can be built into any QMK, VIA or Vial firmware.
The licenses of the libraries CoCoKey is built with are in
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt), installed next to the
program and opened from **Licenses** in the tray icon menu.

---

## 日本語

CoCoKey（ココキー）は、キーボードがいまどのレイヤーにいるか、そのレイヤーで各キーが何をするか、
ほかのレイヤーへの切り替え方を、常に手前に表示するオーバーレイです。

- Vial 対応キーボードをつなぐだけで、キー配列と物理配置を本体から読み込みます。
- VIA 対応キーボード（Remap で設定するものを含む）は、VIA の公開カタログから配置データを
  自動で取得します。カタログにないものは、定義ファイル（VIA 形式の JSON）を
  ウィンドウにドラッグ＆ドロップしてください。古い QMK のファームウェアにも対応しています。
- 普通のキーボードで打つと、標準配列（US / JIS。設定で選びます）の表示に切り替わります。
- キーの押下からレイヤーの切り替え（MO / TO / TG / OSL / TT / LT / DF /
  タップダンス）を追跡します。ファームウェアに[小さな追加](docs/firmware-layer-report.md)
  をすると、キーボードから正確なレイヤーを受け取れます。
- Vial のキーボードのタップダンスは「タップ」「長押し」「2回タップ」「タップして長押し」で表示します。
  キーに乗せると 4 つの動作をすべて、押している間は上の行にそのキーでできることを出します。
  コンボに使うキーには角に番号が付き、組めるキーが光ります。M の隣のボタンで一覧を開けます。
- Svalboard は指ごとのクラスタ配置で表示します。
- トラックボールを動かすとマウスレイヤーに切り替わるキーボード（Svalboard・Keyball・
  cocot・torabo-tsuki・mtk64erp）は、その切り替わりにも追従します。
  キーボード側の初期設定でこの機能がオフの機種は、メニューでオンにしてください。
- レイヤーを追えないとき（Vial でロック中・一時停止中・Vial の起動中・未接続）は、
  キーボードの図が薄くなり、図の真ん中に理由が出ます。
- 上部をドラッグで移動、縁や角のドラッグで拡大縮小。不透明度、クリック透過、
  レイヤー名の変更に対応しています。
- 設定の「Windows の起動時に開く」をオンにすると、サインインしたときに CoCoKey が開きます（最初はオフです）。
- 設定かタスクトレイのメニューで「押したキーを強調表示」をオンにすると、キー全体が暗くなり、
  押しているキーだけが光ります。
- Vial・VIA（デスクトップ版）を起動するとすぐに通信を止め、閉じるとキー配列を読み直します。
  ブラウザで動く設定ツール（Vial / VIA / Remap）で編集するときは、タスクトレイのメニューから「一時停止」を選び、
  編集が終わったら「再開」を選んでください。

### 入手とアンインストール

[Releases](../../releases) のページから `CoCoKey_<版>_x64-setup.exe` をダウンロードして実行してください。
管理者の権限は要りません（使っている Windows のユーザーにだけインストールされます）。

アンインストールは、Windows の「設定 → アプリ」で CoCoKey を選んで行います。

### 動作環境

- Windows 10 / 11
- レイヤーの追跡には、Vial か VIA のファームウェアのキーボードが要ります。
- Vial のキーボードは、Vial でロックを解除した状態で使ってください（ロック中はキーの押下を読めません）。
  `VIAL_INSECURE` で作ったキーボード（Svalboard など）は常に解除されています。
  抜き差しで再びロックされるキーボードもあります。そのときは解除の案内が出ます。

### プライバシー

- キーボードには何も書き込みません。
- 最後に打ったキーボードを見分けるために、キーボードの入力を受け取っています。
  受け取るのは「いま押されているキー」だけで、入力を記録・保存することはありません。
- 起動時と起動中の 1 日 1 回、新しいバージョンがあるかを `api.piftoworks.com` に問い合わせます。
  送るのは CoCoKey のバージョンと OS・CPU の種類（例: `0.1.0`・`windows`・`x86_64`）だけです。
  キーボードの情報や入力した内容は送りません。設定の「更新の確認」をオフにすると問い合わせません。
  新しいバージョンが出ると、ウィンドウの中か Windows の通知で 1 回だけ表示します。
  押すとダウンロードページを開きます。ダウンロードやインストールを勝手に行うことはありません。
- VIA のキーボードの配置データが PC にないときは、VIA の公開カタログ（`usevia.app`）から
  USB の ID で取得します。
- ほかには何も送りません。

### できないこと

- キーの押下から再現しているため、コンボ・キーオーバーライド・独自のファームウェアのコードによる
  レイヤーの切り替えは追えません。正確に追うにはファームウェアの追加部品を使ってください。
- Vial・VIA のキーボードのキーの文字は、Windows のキーボードの設定が US 配列のときの文字で表示します。
  CoCoKey は Windows のキーボードの配列の設定を読まないため、JIS などの設定で使うと、
  記号のキーで表示と実際に入力される文字が違うことがあります。
- 普通のキーボードの表示は、設定の「標準の配列」で US / JIS を選びます（最初は US）。
  こちらも Windows の設定には合わせません。

## ライセンス

CoCoKey は [GNU General Public License v3.0](LICENSE) で公開しています。
[`firmware/`](firmware/) のファームウェア用の追加部品は、QMK と同じ
[GNU General Public License v2.0 以降](firmware/LICENSE) です。QMK / VIA / Vial の
ファームウェアにそのまま組み込めます。
CoCoKey に組み込んでいるライブラリのライセンスは [`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt) にあり、
タスクトレイのメニューの「ライセンス」から開けます。
