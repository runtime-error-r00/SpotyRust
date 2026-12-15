# Oxide

**Lightweight Rust client for Spotify**

Client desktop nativo e leggero per Spotify, scritto in Rust. Richiede un
account Spotify Premium. Sistemi supportati: Windows 11 e Ubuntu.

Progetto personale per utenti tecnici, non affiliato a Spotify. Può suonare con
due motori audio, scelti al primo avvio:

- **[Soloist](https://developer.spotify.com/documentation/soloist)** (consigliato):
  il player headless ufficiale di Spotify. Ogni utente lo scarica da Spotify e
  crea la propria API key.
- **[librespot](https://github.com/librespot-org/librespot)**: basta il login, ma è
  un client **non ufficiale**, che può violare i termini di Spotify e comportare
  rischi per l'account. Con molti account recenti Spotify
  [nega le chiavi audio](https://github.com/librespot-org/librespot/issues/1649):
  l'accesso riesce ma nessun brano suona.

Stato: **Fase 4**, playlist, brani salvati, album e ricerca. La riproduzione è
ancora di un brano alla volta: coda, precedente e successivo arrivano nella Fase 5.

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

## Primo avvio con Soloist

1. Premi **Pagina di download**, scarica l'archivio per il tuo sistema ed estrailo
   nella cartella che si apre con **Apri cartella**.
2. Premi **Crea chiave**, genera la API key e incollala nell'app.
3. Premi **Continua**. La prima volta apri l'app Spotify sul telefono o sul PC,
   nella stessa rete, e scegli `Oxide` tra i dispositivi. Se Windows chiede di
   consentire la rete a Soloist, accetta solo per le reti private.
4. Collega la libreria come spiegato sotto.

Ogni versione di Soloist **scade dopo 90 giorni**: l'app avvisa 14 giorni prima,
basta estrarre quella nuova al posto della vecchia ad app chiusa. Se l'app viene chiusa
forzatamente Soloist può restare attivo e impedire l'avvio successivo: in quel caso
termina il processo `soloist`.

## Collegare la libreria

Playlist e ricerca usano la Web API di Spotify, che chiede a ogni utente di
registrare la propria app:

1. Nella [dashboard](https://developer.spotify.com/dashboard) crea un'app di nome
   `Oxide`, seleziona **Web API** e usa `http://127.0.0.1:8000/callback` come
   Redirect URI.
2. Copia il **Client ID** nell'app, premi **Collega** e completa l'accesso nel
   browser. Il Client Secret non serve.

L'app chiede solo di leggere playlist e libreria. Il Client ID si può dare anche con
la variabile d'ambiente `OXIDE_CLIENT_ID`. Le playlist create da Spotify non sono
disponibili: la Web API non le fornisce.

Scorciatoie: `Ctrl K` cerca, `Spazio` riproduce o mette in pausa, frecce e `Invio`
scelgono e suonano un brano. Nella ricerca si può incollare anche il link di un brano.

## Dati salvati

| | Windows | Ubuntu |
|---|---|---|
| Impostazioni, accesso alla Web API e di librespot | `%LOCALAPPDATA%\oxide\config` | `~/.config/oxide` |
| Soloist, la sua sessione e la API key | `%LOCALAPPDATA%\oxide\data` | `~/.local/share/oxide` |
| Copertine, al massimo circa 100 MB | `%LOCALAPPDATA%\oxide\cache` | `~/.cache/oxide` |

Sono fuori dal repository. Chi li legge può usare il tuo account: non
condividerli. Per ripartire da zero cancella quelle cartelle.

Mentre Soloist è attivo, gli altri programmi sul computer possono comandare la
riproduzione: la sua API locale non prevede autenticazione.

Se qualcosa non va, i log si attivano con `RUST_LOG=info` (in PowerShell
`$env:RUST_LOG = 'info'`) prima di `cargo run -p app`. Non condividere log ai
livelli `debug` e `trace`: contengono il nome utente e possono contenere token.

L'interfaccia è disegnata con la CPU: a finestra vuota occupa circa 23 MB contro i
128 MB del renderer OpenGL. Su Windows 11 in release, con le playlist e le copertine caricate e nessun brano
in riproduzione: Oxide 63 MB, Soloist 71 MB. Durante la riproduzione
(misure della Fase 2, senza libreria):

| | RAM (working set) |
|---|---|
| Oxide | 32 MB |
| Soloist | 81 MB |
| **Totale** | **113 MB** |
| App ufficiale, per confronto | 1035 MB |

Se il progetto sta su un disco exFAT la compilazione è lenta: conviene spostare
gli artefatti su un disco NTFS o ext4 con la variabile `CARGO_TARGET_DIR`.

## Struttura

| Crate | Ruolo |
|---|---|
| `player-core` | Trait `Player`, `PlayerEvent`, `TrackUri`. Non conosce nessun backend. |
| `backend-soloist` | Avvia Soloist e implementa `Player` tramite il suo WebSocket locale. |
| `backend-librespot` | Accesso a Spotify e implementazione di `Player` con librespot. |
| `spotify-api` | Playlist, libreria e ricerca tramite la Web API. rspotify gestisce accesso e rete. |
| `app` | Interfaccia Slint e stato dell'applicazione. Usa la riproduzione solo tramite `Player`; il backend è scelto in `backend.rs`. |

I comandi vanno dall'app al backend con i metodi di `Player`, che accodano e
ritornano subito. Le risposte tornano come `PlayerEvent` su un canale async: così
la UI non aspetta mai l'audio o la rete.

## Licenze di terze parti

L'interfaccia usa [Slint](https://slint.dev) con la licenza royalty-free, che
richiede di mostrare l'attribuzione a chi riceve l'applicazione.
