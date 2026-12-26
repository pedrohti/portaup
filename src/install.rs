//! Baixa o arquivo do release e instala por cima da pasta do app, preservando arquivos que não vêm no pacote
//! (configurações e dados de apps portáteis).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::source::{Asset, agent};
use crate::tr;

/// Pasta temporária apagada em qualquer saída.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Retorna o executável do app (relativo a `dir`).
pub fn install(asset: &Asset, dir: &Path, exe: &str, app_name: &str, progress: &dyn Fn(f32)) -> Result<String, String> {
    let tmp = TempDir(std::env::temp_dir().join(format!("Obtainer-{}-{}", std::process::id(), app_name)));
    let _ = fs::remove_dir_all(&tmp.0);
    fs::create_dir_all(&tmp.0).map_err(|e| e.to_string())?;
    // O nome vem do servidor: só o último componente, nunca um caminho.
    let name = Path::new(&asset.name).file_name().ok_or(tr("invalid file name", "nombre de archivo inválido", "nome de arquivo inválido"))?;
    let file = tmp.0.join(name);
    let hash = download(&asset.url, &file, progress)?;
    check_digest(asset.digest.as_deref(), &hash)?;
    install_file(&file, &tmp.0.join("pacote"), dir, exe, app_name)
}

/// Sem digest sha256 no release não há com o que comparar: segue só com a proteção do HTTPS.
fn check_digest(expected: Option<&str>, hash: &str) -> Result<(), String> {
    match expected.and_then(|d| d.strip_prefix("sha256:")) {
        Some(e) if !e.eq_ignore_ascii_case(hash) => Err(tr(
            "the downloaded file does not match the release's SHA-256; nothing was installed",
            "el archivo descargado no coincide con el SHA-256 del release; no se instaló nada",
            "o arquivo baixado não confere com o SHA-256 do release; nada foi instalado",
        )
        .into()),
        _ => Ok(()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Retorna o SHA-256 (hex) do arquivo baixado.
fn download(url: &str, to: &Path, progress: &dyn Fn(f32)) -> Result<String, String> {
    let resp = agent().get(url).call().map_err(|e| format!("download: {e}"))?;
    let total: Option<u64> = resp.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok());
    let mut body = resp.into_body().into_reader();
    let mut out = File::create(to).map_err(|e| e.to_string())?;
    let (mut buf, mut done, mut last) = (vec![0; 1 << 16], 0u64, -1i32);
    let mut sha = Sha256::new();
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("download: {e}"))?;
        if n == 0 {
            return Ok(hex(&sha.finalize()));
        }
        sha.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        if let Some(t) = total.filter(|t| *t > 0) {
            let pct = (done * 100 / t) as i32;
            if pct != last {
                last = pct;
                progress(pct as f32 / 100.0);
            }
        }
    }
}

fn install_file(file: &Path, staging: &Path, dir: &Path, exe: &str, app_name: &str) -> Result<String, String> {
    let lower = file.to_string_lossy().to_lowercase();
    let mut root = staging.to_path_buf();
    if lower.ends_with(".zip") {
        let zip = File::open(file).map_err(|e| e.to_string())?;
        // `extract` recusa entradas com "../" ou caminho absoluto.
        zip::ZipArchive::new(zip).and_then(|mut z| z.extract(staging)).map_err(|e| format!("{}: {e}", tr("invalid zip", "zip inválido", "zip inválido")))?;
    } else if lower.ends_with(".7z") {
        // Também recusa entradas com "../" ou caminho absoluto.
        sevenz_rust2::decompress_file(file, staging).map_err(|e| format!("{}: {e}", tr("invalid 7z", "7z inválido", "7z inválido")))?;
    } else if lower.ends_with(".exe") {
        fs::create_dir_all(staging).map_err(|e| e.to_string())?;
        // Exe solto: mantém o nome já usado, mesmo que o arquivo novo traga a versão no nome.
        let name = match Path::new(exe).file_name() {
            Some(n) => n.to_os_string(),
            None => file.file_name().unwrap_or_default().to_os_string(),
        };
        fs::copy(file, staging.join(name)).map_err(|e| e.to_string())?;
    } else {
        return Err(tr("unsupported format (only .zip, .7z and .exe); adjust the filter", "formato no soportado (solo .zip, .7z y .exe); ajusta el filtro", "formato não suportado (só .zip, .7z e .exe); ajuste o filtro").into());
    }
    if !lower.ends_with(".exe") {
        // Pacotes "app-1.2/..." com uma pasta só: instala o conteúdo dela.
        let entries: Vec<_> = fs::read_dir(staging).map_err(|e| e.to_string())?.flatten().collect();
        if let [only] = &entries[..]
            && only.path().is_dir()
        {
            root = only.path();
        }
    }

    let mut files = Vec::new();
    walk(&root, &root, &mut files).map_err(|e| e.to_string())?;
    if files.is_empty() {
        return Err(tr("empty package", "paquete vacío", "pacote vazio").into());
    }

    // Confere tudo antes de copiar: com o app aberto, não deixa a instalação pela metade.
    for rel in &files {
        let dest = dir.join(rel);
        if dest.is_file() && OpenOptions::new().write(true).open(&dest).is_err() {
            return Err(format!("{} {}", rel.display(), tr("is in use: close the app and try again", "está en uso: cierra la app e inténtalo de nuevo", "está em uso: feche o app e tente de novo")));
        }
    }
    for rel in &files {
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::copy(root.join(rel), &dest).map_err(|e| format!("{}: {e}", rel.display()))?;
    }

    if !exe.is_empty() && dir.join(exe).is_file() {
        return Ok(exe.to_string());
    }
    Ok(guess_exe(&files, app_name).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default())
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let path = e?.path();
        if path.is_dir() {
            walk(base, &path, out)?;
        } else {
            out.push(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
        }
    }
    Ok(())
}

/// .exe mais raso; entre esses, o de nome igual ao do app, depois o que contém o nome, sem ser
/// desinstalador, atualizador ou ferramenta de linha de comando (eden-cli, azahar-room).
fn guess_exe(files: &[PathBuf], app_name: &str) -> Option<PathBuf> {
    let app = app_name.to_lowercase();
    files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
        .min_by_key(|p| {
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
            let helper = ["unins", "uninstall", "update", "crash", "helper", "vc_redist"].iter().any(|h| stem.contains(h));
            let aux = stem.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "cli" | "cmd" | "room" | "tool" | "server"));
            (helper, p.components().count(), stem != app, aux, !stem.contains(&app), stem)
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> TempDir {
        let d = std::env::temp_dir().join(format!("portaup-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        TempDir(d)
    }

    fn make_zip(path: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in files {
            z.start_file(*name, opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn confere_sha256() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let hash = hex(&Sha256::digest(b"abc"));
        assert_eq!(hash, abc);
        assert!(check_digest(Some(&format!("sha256:{abc}")), &hash).is_ok());
        assert!(check_digest(Some(&format!("sha256:{}", "0".repeat(64))), &hash).is_err());
        assert!(check_digest(None, &hash).is_ok());
    }

    #[test]
    fn atualiza_zip_preservando_dados() {
        let t = tmp("zip");
        let (app, pkg) = (t.0.join("app"), t.0.join("pkg.zip"));
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("config.ini"), "do usuario").unwrap();
        make_zip(&pkg, &[("App-1.2/App.exe", "v2"), ("App-1.2/unins000.exe", "x"), ("App-1.2/lib/a.dll", "dll")]);

        let exe = install_file(&pkg, &t.0.join("stage"), &app, "", "app").unwrap();
        assert_eq!(exe, "App.exe");
        assert_eq!(fs::read_to_string(app.join("App.exe")).unwrap(), "v2");
        assert_eq!(fs::read_to_string(app.join("lib").join("a.dll")).unwrap(), "dll");
        assert_eq!(fs::read_to_string(app.join("config.ini")).unwrap(), "do usuario");
    }

    #[test]
    fn escolhe_exe_principal() {
        let files = |n: &[&str]| n.iter().map(PathBuf::from).collect::<Vec<_>>();
        let pick = |n: &[&str], app| guess_exe(&files(n), app).unwrap().to_string_lossy().into_owned();
        assert_eq!(pick(&["azahar-room.exe", "azahar.exe"], "azahar"), "azahar.exe");
        assert_eq!(pick(&["eden-cli.exe", "eden.exe"], "eden"), "eden.exe");
        assert_eq!(pick(&["lichii-updater.exe", "eden-cli.exe", "lichii.exe", "vc_redist.x64.exe"], "Lichii"), "lichii.exe");
        assert_eq!(pick(&["updater.exe", "pcsx2-qt.exe"], "pcsx2"), "pcsx2-qt.exe");
    }

    #[test]
    fn exe_solto_mantem_nome() {
        let t = tmp("exe");
        let (app, new) = (t.0.join("app"), t.0.join("tool-2.0.exe"));
        fs::write(&new, "v2").unwrap();
        let exe = install_file(&new, &t.0.join("s1"), &app, "", "tool").unwrap();
        assert_eq!(exe, "tool-2.0.exe");
        let newer = t.0.join("tool-3.0.exe");
        fs::write(&newer, "v3").unwrap();
        assert_eq!(install_file(&newer, &t.0.join("s2"), &app, &exe, "tool").unwrap(), exe);
        assert_eq!(fs::read_to_string(app.join(&exe)).unwrap(), "v3");
    }

    /// Premissa da checagem "em uso": o Windows não abre para escrita um .exe em execução.
    #[test]
    fn recusa_app_em_execucao() {
        let t = tmp("busy");
        let (app, pkg) = (t.0.join("app"), t.0.join("pkg.zip"));
        fs::create_dir_all(&app).unwrap();
        fs::copy(r"C:\Windows\System32\PING.EXE", app.join("ping.exe")).unwrap();
        make_zip(&pkg, &[("a.txt", "novo"), ("ping.exe", "novo")]);
        let mut child = std::process::Command::new(app.join("ping.exe")).args(["-n", "4", "127.0.0.1"]).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let err = install_file(&pkg, &t.0.join("stage"), &app, "", "ping").unwrap_err();
        let _ = child.kill();
        let _ = child.wait();
        assert!(err.contains("in use"), "{err}");
        assert!(!app.join("a.txt").exists(), "não pode instalar pela metade");
    }

    /// Rede real: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn instala_do_github() {
        let t = tmp("net");
        let repo = crate::source::Repo::parse("https://github.com/sharkdp/fd").unwrap();
        let (_, asset) = repo.latest("", false, "").unwrap().stable.unwrap();
        assert!(asset.digest.as_ref().is_some_and(|d| d.starts_with("sha256:")), "{asset:?}");
        let adulterado = Asset { digest: Some(format!("sha256:{}", "0".repeat(64))), ..asset.clone() };
        assert!(install(&adulterado, &t.0.join("ruim"), "", "fd", &|_| {}).is_err());
        assert!(!t.0.join("ruim").exists(), "não pode instalar com hash errado");
        let exe = install(&asset, &t.0.join("fd"), "", "fd", &|_| {}).unwrap();
        assert_eq!(exe, "fd.exe");
        let out = std::process::Command::new(t.0.join("fd").join(&exe)).arg("--version").output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("fd "));

        // .7z real (pode usar filtros como BCJ2).
        let repo = crate::source::Repo::parse("https://github.com/PCSX2/pcsx2").unwrap();
        let (_, asset) = repo.latest("", false, "").unwrap().stable.unwrap();
        let exe = install(&asset, &t.0.join("pcsx2"), "", "pcsx2", &|_| {}).unwrap();
        assert_eq!(exe, "pcsx2-qt.exe", "{asset:?}");
    }
}
