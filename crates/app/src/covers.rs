//! Copertine: scaricate, ridotte alla misura mostrata e tenute in due cache.

use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use anyhow::{Context, ensure};
use image::{ImageReader, Limits, imageops::FilterType};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use tokio::sync::Semaphore;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Copertine già ridotte: con le misure dell'app sono pochi MB in tutto.
const MEMORY_ENTRIES: usize = 64;
const DISK_BYTES: u64 = 100 * 1024 * 1024;
const MAX_DOWNLOAD: u64 = 5 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;
const PARALLEL: usize = 4;

#[derive(Clone)]
pub struct Covers(Arc<Inner>);

struct Inner {
    dir: PathBuf,
    http: reqwest::Client,
    /// Limita anche le immagini decodificate insieme, quindi il picco di memoria.
    slots: Semaphore,
    /// Dalla meno alla più recente.
    memory: Mutex<VecDeque<((String, u32), Pixels)>>,
}

impl Covers {
    pub fn new(dir: PathBuf) -> anyhow::Result<Self> {
        fs::create_dir_all(&dir)?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .https_only(true)
            .build()?;
        Ok(Self(Arc::new(Inner {
            dir,
            http,
            slots: Semaphore::new(PARALLEL),
            memory: Mutex::default(),
        })))
    }

    /// Copertina con lato al massimo di `size` pixel. Richiede il runtime di tokio.
    pub async fn get(self, url: String, size: u32) -> anyhow::Result<Pixels> {
        let key = (url, size);
        if let Some(pixels) = self.0.recall(&key) {
            return Ok(pixels);
        }
        let _slot = self.0.slots.acquire().await?;
        let file = self.0.dir.join(file_name(&key.0));
        let bytes = match tokio::fs::read(&file).await {
            Ok(bytes) => bytes,
            Err(_) => {
                let bytes = self.0.download(&key.0).await?;
                // Senza cache su disco l'app funziona lo stesso.
                if let Err(e) = tokio::fs::write(&file, &bytes).await {
                    log::warn!("copertina non salvata: {e}");
                }
                bytes
            }
        };
        match tokio::task::spawn_blocking(move || decode(&bytes, size)).await? {
            Ok(pixels) => {
                self.0.remember(key, pixels.clone());
                Ok(pixels)
            }
            Err(e) => {
                // Un file rovinato non deve restare in cache per sempre.
                let _ = tokio::fs::remove_file(&file).await;
                Err(e)
            }
        }
    }

    /// Cancella le copertine più vecchie oltre il limite. Blocca: non usarla sulla UI.
    pub fn trim_disk(&self) {
        if let Err(e) = trim(&self.0.dir, DISK_BYTES) {
            log::warn!("pulizia copertine non riuscita: {e}");
        }
    }
}

impl Inner {
    fn recall(&self, key: &(String, u32)) -> Option<Pixels> {
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let index = memory.iter().position(|(known, _)| known == key)?;
        let entry = memory.remove(index)?;
        let pixels = entry.1.clone();
        memory.push_back(entry);
        Some(pixels)
    }

    fn remember(&self, key: (String, u32), pixels: Pixels) {
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        if memory.len() == MEMORY_ENTRIES {
            memory.pop_front();
        }
        memory.push_back((key, pixels));
    }

    async fn download(&self, url: &str) -> anyhow::Result<Vec<u8>> {
        let response = self.http.get(url).send().await?.error_for_status()?;
        let size = response.content_length().unwrap_or(0);
        ensure!(size <= MAX_DOWNLOAD, "copertina troppo grande: {size} byte");
        Ok(response.bytes().await?.into())
    }
}

/// Nome unico e valido su ogni sistema, qualunque sia l'indirizzo.
fn file_name(url: &str) -> String {
    let name: String = url
        .trim_start_matches("https://")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    // A distinguere le immagini è la fine; i nomi di file hanno un limite di 255.
    name[name.len().saturating_sub(200)..].to_owned()
}

fn decode(bytes: &[u8], size: u32) -> anyhow::Result<Pixels> {
    let mut reader = ImageReader::new(io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let mut image = reader.decode().context("copertina non valida")?;
    if image.width() > size || image.height() > size {
        image = image.resize(size, size, FilterType::Triangle);
    }
    let image = image.into_rgba8();
    Ok(Pixels::clone_from_slice(
        image.as_raw(),
        image.width(),
        image.height(),
    ))
}

fn trim(dir: &Path, max_bytes: u64) -> io::Result<()> {
    let mut files = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let info = entry.metadata()?;
        if info.is_file() {
            let time = info.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((time, info.len(), entry.path()));
        }
    }
    files.sort();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        fs::remove_file(path)?;
        total -= len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_safe_and_distinct() {
        let a = file_name("https://i.scdn.co/image/ab67");
        assert_eq!(a, "i_scdn_co_image_ab67");
        assert_ne!(a, file_name("https://i.scdn.co/image/ab68"));
        assert!(file_name(&format!("https://x/{}", "a".repeat(900))).len() <= 200);
    }

    #[test]
    fn covers_shrink_to_the_shown_size() {
        let mut jpeg = io::Cursor::new(vec![]);
        image::RgbImage::new(300, 150)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let pixels = decode(jpeg.get_ref(), 60).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (60, 30));
        assert!(decode(b"non sono un'immagine", 60).is_err());
    }

    #[test]
    fn trimming_respects_the_limit() {
        let dir = std::env::temp_dir().join(format!("oxide-covers-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["a", "b", "c"] {
            fs::write(dir.join(name), [0; 10]).unwrap();
        }
        trim(&dir, 15).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
