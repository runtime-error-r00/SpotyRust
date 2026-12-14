# spotyrust

Client desktop nativo e leggero per Spotify, scritto in Rust. Richiede un
account Spotify Premium. Sistemi supportati: Windows 11 e Ubuntu.

Progetto personale, non affiliato a Spotify. La riproduzione usa
[librespot](https://github.com/librespot-org/librespot), un client **non
ufficiale**: usarlo può violare i termini di Spotify e comportare rischi per
l'account.

Stato: **Fase 2**, accesso e riproduzione di un brano alla volta.

## Requisiti

Rust 1.95 o successivo, installato con [rustup](https://rustup.rs) (la versione
nei pacchetti di Ubuntu può essere troppo vecchia).

**Windows**: Visual Studio Build Tools con il carico di lavoro C++.

```powershell
winget install --id Microsoft.VisualStudio.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

```powershell
winget install --id Rustlang.Rustup -e
```

**Ubuntu**: compilatore C, più gli header di ALSA (audio), OpenSSL (TLS) e
fontconfig (font).

```bash
sudo apt install build-essential pkg-config libasound2-dev libssl-dev libfontconfig1-dev
```

## Compilare e avviare

```bash
cargo run -p app
```

Versione ottimizzata, in `target/release/`:

```bash
cargo build --release -p app
```

Controlli prima di un commit:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Uso

1. Premi **Accedi con Spotify**: si apre il browser, l'app non vede la password.
   L'attesa scade dopo 5 minuti. La porta locale 8898 deve essere libera.
2. Incolla il link di un brano (in Spotify: Condividi, Copia link) o il suo URI
   `spotify:track:...` e premi Invio.

Dopo il primo accesso le credenziali restano sul PC, fuori dal repository.
Chi legge quel file può usare il tuo account: non condividerlo. Per uscire
cancella `credentials.json`:

- Windows: `%LOCALAPPDATA%\spotyrust\config\`
- Ubuntu: `~/.config/spotyrust/`

Se qualcosa non va, i log si attivano con `RUST_LOG=info` (in PowerShell
`$env:RUST_LOG = 'info'`) prima di `cargo run -p app`. Non condividere log al
livello `trace`: contengono token.

L'interfaccia è disegnata con la CPU. A finestra vuota, su Windows 11 in release,
occupa circa 23 MB di RAM (working set) contro i 128 MB del renderer OpenGL.

Se il progetto sta su un disco exFAT la compilazione è lenta: conviene spostare
gli artefatti su un disco NTFS o ext4 con la variabile `CARGO_TARGET_DIR`.

## Struttura

| Crate | Ruolo |
|---|---|
| `player-core` | Trait `Player`, `PlayerEvent`, `TrackUri`. Non conosce nessun backend. |
| `backend-librespot` | Accesso a Spotify e implementazione di `Player` con librespot. |
| `spotify-api` | Wrapper sottile su rspotify (Fase 4). |
| `app` | Interfaccia Slint e stato dell'applicazione. Usa la riproduzione solo tramite `Player`; il backend è scelto in `backend.rs`. |

I comandi vanno dall'app al backend con i metodi di `Player`, che accodano e
ritornano subito. Le risposte tornano come `PlayerEvent` su un canale async: così
la UI non aspetta mai l'audio o la rete.

## Licenze di terze parti

L'interfaccia usa [Slint](https://slint.dev) con la licenza royalty-free, che
richiede di mostrare l'attribuzione a chi riceve l'applicazione.
