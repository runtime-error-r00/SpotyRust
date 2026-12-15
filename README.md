# Oxide

**Lightweight Rust client for Spotify**

[![Made with Slint](https://github.com/slint-ui/slint/raw/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

Client desktop nativo e leggero per Spotify, scritto in Rust. Richiede un
account Spotify Premium. Sistemi supportati: Windows 11 e Ubuntu.

Progetto personale, non affiliato a Spotify. L'audio lo suona
[Soloist](https://developer.spotify.com/documentation/soloist), il player headless
ufficiale di Spotify: ogni utente lo scarica da Spotify e crea la propria API key.

Stato: **Fase 7**, playlist, brani salvati, album, ricerca, player completo con
coda, scorciatoie modificabili, mini player sempre in primo piano e tasti
multimediali. Se Soloist si chiude da solo, Oxide lo riavvia.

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

**Ubuntu**: compilatore C, più gli header di ALSA (audio), OpenSSL (TLS),
fontconfig (font) e D-Bus (tasti multimediali).

```bash
sudo apt install build-essential pkg-config libasound2-dev libssl-dev libfontconfig1-dev libdbus-1-dev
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

GitHub li ripete a ogni push e pull request (`.github/workflows/ci.yml`). Un tag
come `v0.1.0` compila l'exe e prepara una release in bozza con exe e licenze
(`.github/workflows/release.yml`): diventa scaricabile solo dopo averla pubblicata
dalla pagina Releases.

```bash
git tag v0.1.0
git push origin v0.1.0
```

## Primo avvio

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

L'app chiede di leggere playlist, libreria e artisti seguiti, di avviare la
riproduzione da un brano preciso, di salvare brani e di creare playlist private.
Quando una nuova versione chiede un permesso in più, Oxide propone di premere di
nuovo **Collega**. Il Client ID si può dare anche con
la variabile d'ambiente `OXIDE_CLIENT_ID`. Le playlist create da Spotify non sono
disponibili: la Web API non le fornisce.

**Playlist**, **Album** e **Artisti** si vedono a griglia di copertine o come
elenco: il pulsante in alto a destra le alterna e Oxide ricorda la scelta. Le
copertine grandi si caricano solo mentre la pagina è aperta.

**Artisti** mostra gli artisti che segui; ognuno apre i suoi album e singoli.
**Riproduci** sulla pagina di un artista lascia scegliere i brani a Spotify: la Web
API non fornisce più i suoi brani più ascoltati.

Scorciatoie: `Ctrl K` cerca, `Spazio` riproduce o mette in pausa, `Ctrl Destra` e
`Ctrl Sinistra` passano al brano successivo o precedente, frecce e `Invio` scelgono e
suonano un brano, `A` lo aggiunge alla coda, `Q` mostra la coda, `M` passa al mini
player, `?` le elenca tutte. Nella ricerca si può incollare anche il link di un brano.

Si cambiano nel file `config.json` della cartella delle impostazioni, alla voce
`shortcuts`, e valgono dal prossimo avvio. Si scrivono come `Ctrl+K`, `Alt+Shift+N`,
`Space`, `Right` o `F1`. Un tasto scritto male torna a quello predefinito.

Il mini player riduce la finestra a una barra sempre in primo piano. Sopra i giochi
a schermo intero esclusivo non compare: serve la modalità finestra o finestra senza
bordi.

I tasti multimediali della tastiera e delle cuffie comandano Oxide anche mentre è in
secondo piano. Su Windows il brano compare nel riquadro del volume, su Linux nei
controlli multimediali del desktop. Su Windows, passando il mouse sull'icona di
Oxide nella barra delle applicazioni, sotto l'anteprima compaiono Precedente,
Pausa e Successivo.

Se la musica suona su un altro dispositivo dello stesso account, **Suona qui** la
sposta su Oxide.

La coda è quella di Spotify, quindi si vede e si comanda anche dal telefono.
Spotify non permette di togliere o riordinare i brani in coda. **Salva** nel pannello
della coda crea una playlist privata con il brano in corso e i prossimi 10.

## Dati salvati

| | Windows | Ubuntu |
|---|---|---|
| Impostazioni e accesso alla Web API | `%LOCALAPPDATA%\oxide\config` | `~/.config/oxide` |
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
128 MB del renderer OpenGL. Misure su Windows 11 in release, con playlist e copertine
caricate, per 30 secondi (CPU in percentuale di un core):

| | A riposo | Durante l'ascolto | Ascolto, finestra ridotta a icona |
|---|---|---|---|
| Oxide, CPU | 0,1% | 0,05% | 0,2% |
| Oxide, RAM (working set / privata) | 77 / 40 MB | 80 / 43 MB | 80 / 43 MB |
| Soloist, CPU | 0,4% | 0,7% | 0,3% |
| Soloist, RAM (working set / privata) | 65 / 37 MB | 77 / 46 MB | 77 / 46 MB |

In totale circa 157 MB durante l'ascolto, contro i 1035 MB misurati per l'app
ufficiale. Il working set comprende librerie di sistema condivise con altri
programmi, in parte quelle del riquadro multimediale; la RAM privata è quella
usata solo da Oxide e Soloist.

Se il progetto sta su un disco exFAT la compilazione è lenta: conviene spostare
gli artefatti su un disco NTFS o ext4 con la variabile `CARGO_TARGET_DIR`.

## Struttura

| Crate | Ruolo |
|---|---|
| `player-core` | Trait `Player`, `PlayerEvent`, `TrackUri`. Non conosce nessun backend. |
| `backend-soloist` | Avvia Soloist e implementa `Player` tramite il suo WebSocket locale. |
| `spotify-api` | Playlist, libreria e ricerca tramite la Web API. rspotify gestisce accesso e rete. |
| `app` | Interfaccia Slint e stato dell'applicazione. Usa la riproduzione solo tramite `Player`; il backend è scelto in `backend.rs`. |

I comandi vanno dall'app al backend con i metodi di `Player`, che accodano e
ritornano subito. Le risposte tornano come `PlayerEvent` su un canale async: così
la UI non aspetta mai l'audio o la rete.

## Licenza

Oxide è distribuito, a scelta di chi lo usa, con licenza [MIT](LICENSE-MIT) o
[Apache 2.0](LICENSE-APACHE).

## Licenze di terze parti

L'interfaccia usa [Slint](https://slint.dev) con la licenza royalty-free, che
richiede di mostrare il suo badge sulla pagina da cui si scarica l'exe: è in cima
a questo README e andrà anche sul sito.

Logo e icona di Spotify sono marchi di Spotify AB, presi dai file ufficiali delle
[linee guida per sviluppatori](https://developer.spotify.com/documentation/design)
e mostrati come queste chiedono: senza modifiche, bianchi su sfondo scuro, accanto
ai contenuti che vengono da Spotify.
