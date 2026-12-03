# OpenRemote

Klien **SSH, SFTP, RDP dan VNC** ala Termius yang **sepenuhnya offline**, ditulis ulang dari
MyRemote dalam **Rust** dengan UI native **GPUI** (gpui-kit / gpui-component).

Tidak ada akun, server, sinkronisasi, atau telemetri. Host, login, kunci SSH, snippet, proxy,
aturan port forwarding, host key yang dipercaya, riwayat sesi dan log aktivitas disimpan dalam
**satu file vault terenkripsi** di perangkat ini. Koneksi dibuka langsung dari komputer user,
sehingga host di LAN atau VPN lokal bisa dijangkau.

## Status

Semua fitur MyRemote yang tidak bergantung pada server sudah dibawa, dan tampilannya mengikuti
MyRemote (palet zinc Tailwind, ukuran, teks dan tata letak yang sama). Lihat
[Paritas dengan MyRemote](#paritas-dengan-myremote).

## Fitur

| Area | Yang tersedia |
|------|---------------|
| Vault | Kata sandi utama (minimal 8 karakter). Argon2id (64 MiB, 3 iterasi) membuka kunci data acak; isi vault dienkripsi AES-256-GCM. Ganti kata sandi hanya membungkus ulang kunci data. **Ingat di perangkat ini** menyimpan kunci di keychain sistem (Secret Service / Keychain macOS / Credential Manager). File ditulis atomik dengan salinan `.bak` |
| Cadangan | *Pengaturan, Vault*: simpan cadangan (`.orvault`, tetap terenkripsi) dan pulihkan dari file cadangan |
| Host | Grup bertingkat, tag, pencarian, tampilan grid/daftar, menu klik kanan, editor host di drawer. Per host: SSH, RDP, VNC dengan port, login (*Tanya saat konek*, password, private key, atau entri keychain), jump host, kebijakan host key, snippet saat mulai, domain/keamanan/resolusi RDP, mode hanya-lihat VNC. Impor `~/.ssh/config` |
| Koneksi cepat | Ketik `user@host:port` (atau `rdp://…`, `vnc://…`) di pencarian host, palet perintah atau tab baru. Tanpa login tersimpan muncul dialog login (password atau entri keychain) yang bisa disimpan |
| Tab | Tab baru (`+`, Ctrl+Shift+T): host terakhir, semua host dengan tombol SSH/SFTP/RDP/VNC/Editor. Palet perintah (Ctrl+Shift+K). Menu tab: tampilkan berdampingan, tutup tab lain, tutup semua. Konfirmasi sebelum menutup tab yang tersambung |
| Terminal | alacritty_terminal yang digambar GPUI: 256/true color, aplikasi layar penuh, scrollback yang bisa diatur, kursor blok/garis/garis bawah dan berkedip, seleksi mouse, salin/tempel (Ctrl+C/V opsional, klik kanan menu atau langsung, klik tengah, salin saat memilih, konfirmasi tempel banyak baris), cari (Ctrl+Shift+F, huruf besar/regex), zoom, 8 skema warna MyRemote, layar koneksi dengan log per tahap. **Split** sampai 4 panel dalam satu tab dengan broadcast input, panel snippet, simpan output |
| SFTP | Dua panel (komputer ini ↔ host, atau host ↔ host), navigasi, path bisa diketik, unggah file/folder, salin antar panel (juga seret), progres dan batal, folder baru, ganti nama, ubah permission, salin path, hapus, file tersembunyi opsional, buka file atau folder host di **editor kode** |
| Editor kode | Pohon folder remote, beberapa file terbuka, simpan (Ctrl+S), tutup file (Ctrl+W), cari & ganti (Ctrl+F / Ctrl+H, panel ala CodeMirror), ke baris (Ctrl+G), syntax highlighting (tree-sitter; bahasa dari nama file atau baris `#!`) dengan warna dan font dari skema terminal, deteksi file berubah di host (timpa atau muat ulang), file/folder baru, ganti nama, download, hapus, wrap, posisi kursor |
| RDP & VNC | IronRDP dan vnc-rs native di dalam tab: mouse, keyboard (RDP: kode tombol, atau Unicode untuk layout non-US), clipboard teks dua arah, **file lewat clipboard RDP** (*Kirim file* / seret ke layar, *Unduh N file* yang disalin di remote), tombol Ctrl+Alt+Del / Windows, resolusi (otomatis mengikuti tab, layar perangkat, preset, ukuran lain), pas jendela/ukuran asli dan hanya-lihat (VNC), layar penuh, lewat jump host |
| Jaringan | Jump host; proxy per host atau grup (SOCKS5, SOCKS4, HTTP CONNECT, dengan login); proxy aplikasi (tanpa, sistem, manual) dengan daftar pengecualian dan opsi untuk koneksi host |
| Port forwarding | Lokal (-L), remote (-R), dinamis (-D: SOCKS5/SOCKS4/HTTP CONNECT), mulai/hentikan dengan status dan jumlah koneksi |
| Kunci SSH | Buat Ed25519/RSA (dengan passphrase), salin public key, pasang ke host (seperti `ssh-copy-id`) |
| Known hosts | TOFU atau ketat, key yang berubah ditolak, pindai fingerprint sebelum mempercayai |
| Riwayat | Sesi (host, protokol, durasi, byte, alasan berakhir) dengan buka lagi / hentikan, dan log aktivitas vault |
| Asisten AI | Panel samping (Ctrl+Shift+L): provider Anthropic (Claude) dan OpenAI-compatible (OpenAI, Gemini, OpenRouter, Ollama, LM Studio), riwayat chat (dienkripsi dengan kunci vault), sertakan isi terminal. Tool: daftar host, jalankan perintah, baca/tulis file, isi folder, lihat dan kendalikan desktop RDP/VNC (screenshot, klik, ketik, tombol). Perintah yang hanya membaca langsung jalan; yang lain meminta izin (sekali / untuk sesi ini / tolak). Desktop yang dikendalikan AI diberi bar "Dikendalikan AI" dengan *Ambil alih* |
| MCP | **Server MCP** lokal (Streamable HTTP di 127.0.0.1 dengan token, plus jembatan stdio `openremote mcp`) sehingga Claude Desktop / Claude Code / Cursor bisa memakai host di vault dengan izin yang sama. **Klien MCP**: tool dari server MCP lain (HTTP atau perintah) tersedia untuk asisten |

### Pintasan

| Tombol | Aksi |
|--------|------|
| Ctrl+Shift+K | Palet perintah |
| Ctrl+Shift+T | Tab baru (pilih host) |
| Ctrl+Shift+N | Koneksi cepat |
| Ctrl+Shift+W | Tutup tab |
| Ctrl+Tab, Ctrl+Shift+] / Ctrl+Shift+Tab, Ctrl+Shift+[ | Tab berikut / sebelumnya |
| Ctrl+Shift+H | Halaman vault |
| Ctrl+Shift+D | Belah terminal |
| Ctrl+Shift+L | Asisten AI |
| Ctrl+, | Pengaturan |
| Ctrl+Shift+C / V, Ctrl+Insert / Shift+Insert | Salin / tempel di terminal |
| Ctrl+Shift+F | Cari di terminal |
| Ctrl+= / Ctrl+- / Ctrl+0 | Zoom terminal |
| Ctrl+S / Ctrl+W | Simpan / tutup file di editor |
| Ctrl+F, Ctrl+H / Ctrl+G | Cari & ganti / ke baris di editor |
| Ctrl+Q | Keluar |

## Paritas dengan MyRemote

Setiap layar dan komponen frontend MyRemote (`desktop/frontend/src`) dibandingkan dengan
screenshot dan kode sumbernya. Ukuran, warna (palet zinc Tailwind), teks, urutan menu dan
perilaku keyboard/mouse mengikuti MyRemote.

Semua 102 komponen `.vue` MyRemote tercantum di bawah ini.

| MyRemote | OpenRemote |
|----------|------------|
| App, MainView, AppLogo, HostAvatar, ProtocolBadge | sama |
| Shell: TabStrip (menu tab, tab baru, *Semua tab*, klik tengah menutup), Sidebar, CommandPalette, NewTabPicker, QuickConnectDialog, TabDragLayer & tile (header tile, *Tampilkan sendiri*) | sama |
| Halaman vault: HostsView (grid/daftar, menu host & grup, pilih jenis host, editor host di drawer, impor), KeychainView, ForwardsView, ProxiesView, SnippetsView, KnownHostsView, HistoryView (berjalan, pager) | sama |
| Editor: EditorHost, HostEditor, HostTypeChooser, GroupEditor, ImportDialog, KeyEditor, SnippetEditor, ForwardEditor, ProxyEditor | sama |
| Sesi: ConnectScreen, ConnectLogList, TerminalTab (split, broadcast, snippet, cari, log), TerminalPane | sama |
| SFTP: SftpTab (pilih panel *Panel kiri/kanan: tampilkan*, tukar, sesi berakhir + *Pilih lain*), FilePane (menu file & latar, Folder baru / Ganti nama / Ubah permission, Delete / F2 / Enter / Ctrl+A, kolom digeser ke samping di panel sempit), TransfersPanel | sama |
| Editor kode: EditorTab, FileTree, CodeEditor (lebar explorer bisa diatur, *Semua file*, Wrap, posisi kursor, panel cari/ganti dan ke baris CodeMirror, warna dari skema terminal, *Simpan perubahan?*, *File berubah di server*, *Sudah dihapus dari host*) | sama; tab editor memakai sesi SFTP sendiri dan dipakai ulang untuk folder yang sama |
| Desktop: RdpDisplay, VncDisplay, DesktopToolbar (Tombol, Keyboard Unicode, Pas/Asli, resolusi, hanya lihat, Kirim file, Unduh N file), DesktopResolution, banner sesi berakhir | sama; penunjuk remote menjadi kursor komputer ini (bergerak tanpa jeda, seperti IronRDP/noVNC di MyRemote). GPUI hanya punya kursor standar, jadi gambar penunjuk dari server dikenali bentuknya (panah, I-beam, tangan, resize, pindah, crosshair, larangan; `crates/remote/src/pointer.rs`) |
| AI: AiPanel (saran model dari provider, blok kode *Salin* / *Kirim ke terminal*), AiApprovalHost, AiDesktopBar | sama |
| Pengaturan: SettingsView (Aplikasi / Terminal / AI), AppProxyCard, AiProvidersCard, AiPermissionsCard, McpClientsCard, McpServerCard | sama |
| UI: UiModal, UiDrawer, UiButton, UiInput, UiTextarea, UiSelect, UiSegmented, UiToggle, UiCheckbox, UiBadge, UiPager, ContextMenu, ConfirmHost, ToastHost, EmptyState, PageHeader, LoginPromptModal | sama (menu klik kanan kolom teks dalam bahasa Indonesia) |
| Auth: AuthLayout, UnlockView, FormError | sama (*Buka kunci* membuka vault; tambahan *Lupa kata sandi?* dan *Ingat di perangkat ini*) |

Padanan offline (MyRemote memakai server di sini):

| MyRemote | OpenRemote |
|----------|------------|
| LoginView, RegisterView, VerifyView, ForgotView, RecoveryCodeView, ChangePasswordView, SetupView (alamat server) | *Buat vault* dengan kata sandi utama |
| VaultSwitcher (pribadi/organisasi) | *Vault lokal* |
| Pengaturan *Akun*: Password, Keluar dari perangkat ini | Pengaturan *Vault*: Password (label dan error per kolom sama), *Kunci vault di perangkat ini*, plus buka otomatis dan cadangan & pulihkan |
| Kartu *Server* (alamat server, periksa update) | Kartu *Tentang* (file vault, versi) |
| HistoryView *Di host saya* (sesi pengguna lain di host Anda) | *Aktivitas vault* (log perubahan vault) |
| Sidebar bawah: undangan, akun | Status vault dan tombol kunci |

Tidak ada karena hanya bermakna dengan server: Profil, Enkripsi end-to-end dan 2FA di Akun;
berbagi host (ShareDialog, LoginEditor, *Dibagikan*, *Login saya*, *Memakai login pemilik*,
*Hanya baca*); InvitationsModal; ReloginModal; ServerStatus; organisasi (OrgSettingsView,
OrgMembersView, OrgGroupsView, OrgPoliciesView, OrgSessionsView, OrgAuditView); admin
(AdminUsersView, AdminAuditView); audit dan persetujuan kunci (AuditTable, AuditKeyCard,
KeyApprovals); rekaman sesi (RecordingPlayer, *Sesi ini direkam oleh organisasi*); izin clipboard
dari kebijakan organisasi (*Clipboard tidak diizinkan*); update otomatis (UpdateBanner,
UpdateRequiredView, *Periksa update*).

Tata letak ringkas MyRemote (`layout.compact`) dipakai saat jendela lebih sempit dari 768 px
(jendela bisa dikecilkan sampai 360×480): MobileTopBar menggantikan strip tab, MobileNav (Hosts,
Sesi, Snippets, Lainnya) di bawah halaman vault, sidebar sebagai laci, SessionSheet untuk sesi
yang terbuka, satu sesi per layar, asisten AI selayar penuh, SFTP satu panel dengan pemilih sisi
(tanpa kolom Mode/Diubah), explorer editor sebagai laci, label toolbar terminal disembunyikan,
panel snippet di atas terminal, resolusi RDP otomatis 1280x800, toast di atas. Di bawah 640 px
(`sm`) form menjadi satu kolom dan padding dialog, drawer dan halaman Hosts mengecil seperti
MyRemote.

Tata letak sentuh MyRemote (`layout.touch`, `pointer: coarse`) menyala sendiri, seperti di
Android: pada build Android/iOS, di Linux bila satu-satunya penunjuk adalah layar sentuh (layar
sentuh tanpa mouse/touchpad, dibaca dari `/proc/bus/input/devices`), atau begitu jendela disentuh
di perangkat tanpa mouse/touchpad. Laptop dengan layar sentuh dan touchpad tetap memakai tata letak
mouse, seperti `pointer: coarse` di MyRemote, tapi sentuhannya tetap jalan (ketuk, geser untuk
scroll). `OPENREMOTE_TOUCH=1` memaksanya menyala, `OPENREMOTE_TOUCH=0` mematikannya. Isinya:
KeyBar di bawah terminal (Keyboard, Esc, Tab, Ctrl dan Alt yang menempel untuk tombol berikutnya,
panah, Home/End, PgUp/PgDn, `| / - ~ : *`, F1–F12, urutan xterm seperti `terminalKeys.ts`),
*Pilih teks* (teks terminal dalam dialog untuk dipilih), DesktopKeyBar untuk RDP/VNC (Keyboard,
Ctrl, Alt, Esc, Tab, Win, panah, Home, End, PgUp, PgDn, Del, F1–F12, Ctrl+Alt+Del), mode jari RDP
*Trackpad* (jari menggerakkan kursor yang digambar, ketuk = klik di kursor, ketuk lalu geser =
drag, tekan lama atau ketuk dua jari = klik kanan di kursor, geser dua jari = scroll) dan *Sentuh*
(jari sebagai penunjuk; bawaan di tablet, Trackpad di ponsel), dan cubit untuk zoom 1–4× pada RDP
(titik di antara jari tetap di tempatnya, tampilan mengikuti kursor Trackpad); VNC ukuran *Asli*
digeser dengan jari seperti `dragViewport` noVNC (ketuk tetap klik). Di layar pendek (≤ 520 px,
ponsel miring; untuk desktop juga saat layar penuh) bar tombol disembunyikan dan tombol
*Tampilkan/Sembunyikan bar tombol* muncul di toolbar; ponsel miring juga memakai desktop RDP
1280x800. Ukuran untuk jari: field `h-11 text-base`, item navigasi `py-2.5`, baris pohon file
`h-9`, tombol tutup tab lebih besar, tombol yang biasanya muncul saat hover selalu tampil, tanpa
shortcut Ctrl+Shift+K di kolom cari, tab dan file tidak di-drag, terminal tidak mengambil fokus
sendiri (keyboard layar muncul saat diketuk). Panel SFTP mendapat tombol *Lainnya* dan kolom
*Menu file*, dan folder terbuka dengan sekali ketuk.

Sentuhan di X11: backend X11 GPUI tidak menerima event sentuh (jari hanya datang sebagai mouse
tiruan server X untuk jari pertama), jadi OpenRemote membacanya sendiri lewat XInput 2.2 pada
koneksi X kedua ke jendela yang sama (`crates/app/src/x11_touch.rs`): satu jari diteruskan ke
pengenal gestur GPUI (ketuk, geser untuk scroll dengan momentum, tekan lama, drag), dua jari
ditangani seperti `touchPointer.ts` MyRemote (ketuk = klik kanan, geser bersama = scroll,
merenggang/merapat = cubit). `OPENREMOTE_X11_TOUCH=0` mematikannya. Di Wayland backend GPUI tidak
menerima sentuhan sama sekali dan aplikasi tidak bisa membacanya dari luar; untuk layar sentuh di
sesi Wayland jalankan OpenRemote lewat XWayland (`WAYLAND_DISPLAY= openremote`), yang memakai jalur
X11 ini. Yang khusus Android (*Kirim clipboard*, *Perangkat ini* di SFTP) tidak dibuat karena GPUI
belum bisa dibangun untuk Android (diputuskan bersama pengguna: dilewati, begitu pula fork GPUI
untuk sentuhan Wayland).

Menguji sentuhan tanpa layar sentuh: `scripts/touch-x.sh start` menjalankan Xorg terpisah di `:78`
(driver video dummy, tanpa perangkat input mesin ini) dengan layar sentuh virtual dari driver
`inputtest` xserver; `scripts/touch-x.sh do tap 400 260` (juga `hold`, `drag`, `tap2`, `drag2`,
`pinch`, lihat `scripts/touch.py`) mengirim sentuhan XI2 sungguhan, `scripts/touch-x.sh shot
out.png` mengambil screenshot, `scripts/touch-x.sh stop`. Jalankan app dengan `DISPLAY=:78`.
Seleksi teks GPUI hanya digambar saat jendelanya aktif; di Xvfb tanpa window manager jalankan
`scripts/xin.py focus` dulu.

Layar-layar di atas dibandingkan dengan screenshot MyRemote pada 1440×900 (`target/ui/ref` dari
tur MyRemote, `target/ui/ref2` dari tur tambahan di lingkungan e2e MyRemote): Hosts, pilih jenis
host, editor host (baru dan edit), Koneksi cepat, strip konek cepat, menu host, Keychain dan
editor kunci, Port Forwarding, Proxy dan editornya, Snippets, Known Hosts, Riwayat, Pengaturan
(Aplikasi, Terminal, AI, editor provider), asisten AI (kosong dan dengan jawaban), impor
~/.ssh/config, terminal (split dengan panel snippet, cari, log koneksi), SFTP (dialog folder baru,
menu baris), editor kode (dengan panel cari), desktop RDP dan VNC, dan command palette. Ukuran yang diukur per piksel ikut sama: tinggi
baris tabel dan daftar, line-height teks Tailwind, badge (`ring-inset`), item menu 32 px, baris
terminal (tinggi font, padding `p-1.5`, kolom seperti FitAddon xterm.js), dan kolom Mode SFTP
yang terbungkus dua baris di panel selebar setengah layar.

Terminal mengikuti xterm.js di MyRemote: saat menyempit (mis. setelah split) baris teratas tetap
di layar selama ada ruang kosong di bawah prompt, dan pane aktif tidak diberi bingkai yang
terlihat. Menu tombol "…" pada kartu host muncul di titik klik, sama seperti klik kanan.

Satu perbedaan yang disengaja karena jauh lebih berguna: *Impor dari ~/.ssh/config* juga mengisi
username dan menyambungkan jump host dari ProxyJump (MyRemote hanya menuliskan `ProxyJump nama`
di deskripsi), sehingga host di balik bastion langsung bisa dihubungi.

## Arsitektur

```
crates/
  vault/   or-vault   model data, enkripsi file vault, CRUD + validasi, pembuat "grant" koneksi
  remote/  or-remote  SSH (russh), shell PTY, exec, SFTP, tunnel, proxy, jump host, kunci SSH,
                      impor ~/.ssh/config, RDP (IronRDP), VNC (vnc-rs); runtime Tokio sendiri
  ai/      or-ai      klien model (Anthropic Messages, OpenAI-compatible), tool, klasifikasi
                      perintah baca-saja, server MCP (HTTP + stdio) dan klien MCP
  app/     openremote aplikasi GPUI: design system (ds.rs, setara komponen Ui* MyRemote), buka
                      vault, workspace (sidebar, tab, palet), halaman vault, terminal, SFTP,
                      editor, desktop, asisten AI
```

- UI berjalan di executor GPUI; koneksi berjalan di runtime Tokio (`or_remote::runtime()`), dan
  keduanya bertukar data lewat channel `futures` sehingga tidak ada yang memblokir UI.
- Setiap koneksi meminta *grant* dari vault (`or_vault::grant::grant`): alamat, login yang sudah
  didekripsi, jump host, dan proxy hasil pewarisan grup. Grant hanya ada di memori.
- Konfigurasi non-rahasia ada di `settings.json`; API key provider AI dan token MCP disimpan di
  keychain sistem (tanpa keychain: file `secrets/` yang hanya bisa dibaca user, mode 0600).
  Vault di `vault.orvault`.
  Semuanya di folder konfigurasi OS (`~/.config/OpenRemote` di Linux) atau `OPENREMOTE_HOME`.

## Build & jalankan

Prasyarat: Rust 1.99+ (stable). Di Linux: `libxkbcommon`, `libxcb`, `wayland`, `fontconfig`,
`freetype`, dan driver Vulkan (Mesa sudah cukup).

```bash
cargo run -p openremote                 # development
cargo build --release -p openremote     # target/release/openremote
openremote mcp                          # jembatan stdio ke server MCP aplikasi
```

Catatan: gpui-kit dipin ke `=0.11.0` (memakai `gpui-pre 0.3.14`) karena 0.12 memerlukan fitur
Rust yang belum stabil.

## CI & rilis

GitHub Actions (`.github/workflows/`):

- `ci.yml`, setiap push ke `main`/`master` dan pull request: `cargo clippy -D warnings` (Linux),
  build dan `cargo test --workspace` di Linux, Windows, dan macOS, serta test transfer file lewat
  clipboard RDP dengan server uji `scripts/rdp-file-server`. Test lab (SSH/VNC/RDP sungguhan)
  dilewati karena butuh container.
- `release.yml`, saat tag `vX.Y.Z` di-push: membangun dan menerbitkan GitHub Release berisi
  - `openremote-X.Y.Z-windows-x86_64-setup.exe`: installer (Start menu, ikon desktop opsional,
    uninstaller; dipasang untuk pengguna ini tanpa admin) dan `openremote-X.Y.Z-windows-x86_64.exe`
    untuk dijalankan langsung tanpa instalasi;
  - `openremote-X.Y.Z-macos-universal.dmg`: `OpenRemote.app` untuk Apple silicon dan Intel, seret
    ke Applications;
  - `openremote-X.Y.Z-linux-x86_64.AppImage`: satu file yang langsung jalan di distro apa pun
    (`chmod +x`), dan `openremote_X.Y.Z_amd64.deb` untuk Debian/Ubuntu (`sudo apt install
    ./openremote_X.Y.Z_amd64.deb`). Dibangun di Ubuntu 22.04: butuh glibc 2.35+;
  - `SHA256SUMS`.

  Ikon aplikasi: di Windows tertanam di `.exe` (`crates/app/build.rs`, `assets/appicon.ico`), di
  macOS di bundle, di Linux lewat `openremote.desktop` dan ikon jendela X11. Paket Linux dibuat
  oleh `packaging/linux/package.sh`, installer Windows oleh `packaging/windows/openremote.iss`
  (Inno Setup).

  Tag harus sama dengan `version` di `Cargo.toml` (`[workspace.package]`), kalau tidak workflow
  berhenti. Tag dengan tanda hubung (`v0.2.0-rc.1`) menjadi pre-release. Dijalankan manual
  (*Run workflow*), workflow hanya membangun paket sebagai artifact tanpa membuat rilis.

Merilis versi baru:

```bash
# naikkan version di Cargo.toml ([workspace.package]), lalu
cargo build                             # memperbarui Cargo.lock
git commit -am "Rilis 0.2.0"
git tag v0.2.0 && git push origin main v0.2.0
```

Kebutuhan saat dijalankan: di Linux `libxkbcommon-x11`, `libxcb`, `libdbus` (keychain Secret
Service) dan driver Vulkan (Mesa). Aplikasi macOS hanya ditandatangani ad hoc (belum notarized):
setelah diekstrak, buka lewat klik kanan > Open, atau `xattr -dr com.apple.quarantine
OpenRemote.app`. Di Windows, SmartScreen bisa memperingatkan karena biner tidak ditandatangani.

## Test

```bash
cargo test --workspace                  # unit test vault, remote, ai, app

# Integrasi terhadap server sungguhan (container lab):
docker run -d --rm --name openremote-lab-ssh -p 127.0.0.1:2232:2222 \
  -e PASSWORD_ACCESS=true -e USER_NAME=lab -e USER_PASSWORD=lab \
  linuxserver/openssh-server            # dengan AllowTcpForwarding yes
OPENREMOTE_TEST_SSH=127.0.0.1:2232 cargo test -p or-remote --test lab

# VNC (password labvnc), RDP (abc/abc), dan RDP lewat jump host (alamat RDP dari dalam
# container SSH, lihat `docker inspect openremote-lab-rdp`):
docker run -d --rm --name openremote-lab-vnc -p 127.0.0.1:5911:5901 \
  -e VNC_PW=labvnc -e VNC_RESOLUTION=1280x800 consol/debian-xfce-vnc:v2.0.4
docker run -d --rm --name openremote-lab-rdp -p 127.0.0.1:3399:3389 \
  linuxserver/rdesktop:ubuntu-xfce
OPENREMOTE_TEST_VNC=127.0.0.1:5911 OPENREMOTE_TEST_RDP=127.0.0.1:3399 \
OPENREMOTE_TEST_SSH=127.0.0.1:2232 OPENREMOTE_TEST_RDP_INNER=<ip-container-rdp>:3389 \
OPENREMOTE_TEST_RDP_CONTAINER=openremote-lab-rdp \
  cargo test -p or-remote --test desktops
# File lewat clipboard RDP dengan xrdp butuh xclip di container (apt-get install xclip). Image
# lab dibuat tanpa FUSE untuk xrdp, jadi di sana arah komputer ini -> remote diuji sampai file
# muncul di clipboard remote.

# File lewat clipboard RDP, kedua arah, tanpa container: server RDP uji (IronRDP) yang membaca
# file seperti Windows (daftar file, lalu SIZE dan RANGE di bawah kunci clipboard) lalu
# menawarkan file balik untuk diunduh.
cargo build --release --manifest-path scripts/rdp-file-server/Cargo.toml \
  --target-dir target/rdp-file-server
OPENREMOTE_TEST_RDP_FILE_SERVER=$PWD/target/rdp-file-server/release/rdp-file-server \
  cargo test -p or-remote --test desktops rdp_files_with_a_server_that_reads_them
```

Pemeriksaan UI tanpa desktop (Xvfb + Vulkan software):

```bash
scripts/ui.sh start /tmp/or-home        # jalankan aplikasi di display :77 (UI_SIZE=1440x900)
DISPLAY=:77 scripts/xin.py type "teks"  # keyboard/mouse lewat XTest: type, key, click, drag, move
scripts/ui.sh shot layar.png            # screenshot
scripts/ui.sh stop
```
