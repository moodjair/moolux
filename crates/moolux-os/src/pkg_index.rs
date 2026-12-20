/// Pinned by hand: each line was downloaded once over HTTPS and its SHA-256 recorded.
/// name version sha256 file-in-archive url description
const INDEX: &str = "\
rg 16.0.0 54268ab4643c00a290a29b0086066d64b3f56236dd805ec64629a86f9bd29fd0 rg https://github.com/BurntSushi/ripgrep/releases/download/16.0.0/ripgrep-16.0.0-x86_64-unknown-linux-musl.tar.gz pencari teks super cepat (pengganti grep)\n\
fd 10.5.2 7e2d07fa2b8807642aaec67b7e2972a9fbe4db26fcb340a7372392db42b26694 fd https://github.com/sharkdp/fd/releases/download/v10.5.2/fd-v10.5.2-x86_64-unknown-linux-musl.tar.gz pengganti find, sederhana dan cepat\n\
dust 1.2.8 4480bb9a3936f23cd9a1d5681618821f7f431ae47af0794be99f2baa5a88a60f dust https://github.com/bootandy/dust/releases/download/v1.2.8/dust-v1.2.8-x86_64-unknown-linux-musl.tar.gz pemakaian disk secara visual (pengganti du)\n\
hyperfine 2.0.0 38e59087bd65520930a13cf513d8a493b7043741e8ad62349a8a9929eb61bc5c hyperfine https://github.com/sharkdp/hyperfine/releases/download/v2.0.0/hyperfine-v2.0.0-x86_64-unknown-linux-musl.tar.gz ukur dan bandingkan kecepatan perintah\n\
zoxide 0.11.0 566b8401ac2bf1bb8e3c7f823fc7061624b86ad330862ba99bcebd478dce19b0 zoxide https://github.com/ajeetdsouza/zoxide/releases/download/v0.11.0/zoxide-0.11.0-x86_64-unknown-linux-musl.tar.gz cd pintar yang mengingat folder favorit\n\
just 1.59.0 409044617b6f06517c1035e55ca38c8c856ff8b650e41bc2aa1ef82d5903a23e just https://github.com/casey/just/releases/download/1.59.0/just-1.59.0-x86_64-unknown-linux-musl.tar.gz penjalan perintah proyek (pengganti make)\n\
gping 1.21.0 cea59e22f6faf941f054cf0925433a2e3e4e6c42dc5c778b0265279a5056aeec gping https://github.com/orf/gping/releases/download/gping-v1.21.0/gping-Linux-musl-x86_64.tar.gz ping dengan grafik latensi\n\
bat 0.27.0 350b244087c555d316f82c3c2ee45e3273b4dac2530890be892452eb8aa3d22c bat https://github.com/sharkdp/bat/releases/download/v0.27.0/bat-v0.27.0-x86_64-unknown-linux-musl.tar.gz cat dengan warna sintaks\n\
eza 0.23.5 e06eebab74b73d6b7d51a796a353824b001bea82df077706382e100815d28904 eza https://github.com/eza-community/eza/releases/download/v0.23.5/eza_x86_64-unknown-linux-musl.tar.gz ls modern dengan tampilan pohon\n\
procs 0.14.12 81964faf9d5cd0e9f399d5d0954fb6fe4d4d9f7d3cbec4507633df5a45b11713 procs https://github.com/dalance/procs/releases/download/v0.14.12/procs-v0.14.12-x86_64-linux.zip ps modern dengan warna dan pencarian\n\
tokei 12.1.2 331e77046935d655dce8d97ebb943fcc7e9684586dadf3d197f3df5e760cd31b tokei https://github.com/XAMPPRocky/tokei/releases/download/v12.1.2/tokei-x86_64-unknown-linux-musl.tar.gz hitung baris kode per bahasa\n\
cloudflared 2026.12.0 55a73f40dfac9bee4a3bde83d8e8ff9364ba35816c4921adca949dc4fb9ba3ef cloudflared https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-linux-amd64 Cloudflare Tunnel\n\
tn5250 0.18.0 3877374f0b86c4d7a52ca16b0d7886f614ccb3d3bca1ddeb1f46fac04a428a13 tn5250 https://github.com/moodjair/moolux/releases/download/tn5250-0.18.0/tn5250 terminal 5250 untuk IBM i (AS400)\n\
fzf 0.76.0 7eb7b8db41cd3d996979cc816e79221613aa841ab895943b4156fca44177d4a5 fzf https://github.com/junegunn/fzf/releases/download/v0.76.0/fzf-0.76.0-linux_amd64.tar.gz pencari fuzzy interaktif untuk file, riwayat dan apa saja\n\
jq 1.8.2 b1c22172dd303f3be49e935aa56aa48a8b7a46e0bc838b4997d3bb451495870f jq https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-linux-amd64 baca dan ubah data JSON dari baris perintah\n\
btm 0.15.0 c66d6a0148102f107800919cd0ff6cce8767ae998f3c954b72e37a7f769e3ae2 btm https://github.com/ClementTsang/bottom/releases/download/0.15.0/bottom_x86_64-unknown-linux-musl.tar.gz bottom: monitor sistem dengan grafik CPU, memori dan jaringan\n\
zellij 0.46.1 f3819946d8fd129b46c68890413168bf3abe13f797e620627d7d569b7565f0bf zellij https://github.com/zellij-org/zellij/releases/download/v0.46.1/zellij-no-web-x86_64-unknown-linux-musl.tar.gz multiplexer terminal dengan panel dan tab (pengganti tmux)\n\
miniserve 0.35.0 c630ee030d5d9d83c88c5cc72f43ae215b0c214d64fd7afc92244fe369af2964 miniserve https://github.com/svenstaro/miniserve/releases/download/v0.35.0/miniserve-0.35.0-x86_64-unknown-linux-musl bagikan sebuah folder lewat web dalam satu perintah\n\
gix 0.62.0 bdd6fa1cb52cee3485d5febd9410da5685e2efce30e7053beb106eda0c7e271e gix https://github.com/GitoxideLabs/gitoxide/releases/download/v0.62.0/gitoxide-max-pure-v0.62.0-x86_64-unknown-linux-musl.tar.gz gitoxide: git murni Rust (clone, fetch, log, status)\n\
";
