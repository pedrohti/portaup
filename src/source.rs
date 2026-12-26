//! Descobre a última versão de um app nos releases do GitHub, GitLab ou Gitea/Forgejo (Codeberg).

use std::time::Duration;

use regex::Regex;

use crate::tr;
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    /// "sha256:<hex>" informado pelo GitHub; GitLab, Gitea e releases antigos não têm.
    pub digest: Option<String>,
}

struct Release {
    tag: String,
    published: String,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Kind {
    GitHub,
    GitLab,
    Gitea,
}

#[derive(Debug, PartialEq)]
pub struct Repo {
    kind: Kind,
    host: String,
    path: String,
}

impl Repo {
    /// Aceita o link do repositório ou de qualquer página dentro dele (releases, tree...).
    pub fn parse(url: &str) -> Result<Self, String> {
        let url = url.trim().trim_end_matches('/');
        let rest = url.split_once("://").map_or(url, |(_, r)| r);
        let (host, path) = rest.split_once('/').ok_or(tr("use the repository link: https://host/owner/repo", "usa el enlace del repositorio: https://host/dueño/repo", "use o link do repositório: https://host/dono/repo"))?;
        let host = host.to_lowercase();
        // GitLab separa as páginas internas com "/-/"; nos outros só dono/repo importa.
        let parts: Vec<&str> = path.split("/-/").next().unwrap_or("").split('/').filter(|p| !p.is_empty()).collect();
        let kind = if host == "github.com" {
            Kind::GitHub
        } else if host.contains("gitlab") {
            Kind::GitLab
        } else {
            Kind::Gitea
        };
        let parts = if kind == Kind::GitLab { &parts[..] } else { &parts[..parts.len().min(2)] };
        if parts.len() < 2 {
            return Err(tr("use the repository link: https://host/owner/repo", "usa el enlace del repositorio: https://host/dueño/repo", "use o link do repositório: https://host/dono/repo").into());
        }
        let path = parts.join("/").trim_end_matches(".git").to_string();
        Ok(Self { kind, host, path })
    }

    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    fn releases(&self, token: &str) -> Result<Vec<Release>, String> {
        #[derive(Deserialize)]
        struct Rel {
            tag_name: String,
            #[serde(default)]
            prerelease: bool,
            #[serde(default)]
            draft: bool,
            #[serde(default)]
            upcoming_release: bool,
            #[serde(default, alias = "released_at")]
            published_at: Option<String>,
            assets: Assets,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Assets {
            List(Vec<GhAsset>),
            GitLab { links: Vec<GlLink> },
        }
        #[derive(Deserialize)]
        struct GhAsset {
            name: String,
            browser_download_url: String,
            digest: Option<String>,
        }
        #[derive(Deserialize)]
        struct GlLink {
            name: String,
            url: String,
            direct_asset_url: Option<String>,
        }

        let url = match self.kind {
            Kind::GitHub => format!("https://api.github.com/repos/{}/releases?per_page=30", self.path),
            Kind::GitLab => format!("https://{}/api/v4/projects/{}/releases", self.host, self.path.replace('/', "%2F")),
            Kind::Gitea => format!("https://{}/api/v1/repos/{}/releases?limit=30", self.host, self.path),
        };
        let get = |url: &str| -> Result<serde_json::Value, String> {
            let mut req = agent().get(url).header("Accept", "application/json");
            if self.kind == Kind::GitHub && !token.is_empty() {
                req = req.header("Authorization", &format!("Bearer {token}"));
            }
            req.call()
                .map_err(|e| match e {
                    ureq::Error::StatusCode(403 | 429) if self.kind == Kind::GitHub => {
                        tr("GitHub API limit reached; add a token in Settings", "límite de la API de GitHub alcanzado; pon un token en Configuración", "limite da API do GitHub atingido; coloque um token nas configurações").to_string()
                    }
                    ureq::Error::StatusCode(404) => tr("repository not found or private", "repositorio no encontrado o privado", "repositório não encontrado ou privado").into(),
                    e => e.to_string(),
                })?
                .body_mut()
                .read_json()
                .map_err(|e| format!("{}: {e}", tr("unexpected response", "respuesta inesperada", "resposta inesperada")))
        };
        let mut rels: Vec<Rel> = serde_json::from_value(get(&url)?).map_err(|e| format!("{}: {e}", tr("unexpected response", "respuesta inesperada", "resposta inesperada")))?;
        // Repositórios com muitos nightlies (PCSX2) empurram o último estável para fora da lista.
        // Só nesse caso gasta outra consulta: sem token o GitHub permite 60 por hora.
        if self.kind == Kind::GitHub
            && rels.iter().all(|r| r.prerelease || r.draft)
            && let Ok(v) = get(&format!("https://api.github.com/repos/{}/releases/latest", self.path))
            && let Ok(rel) = serde_json::from_value(v)
        {
            rels.push(rel);
        }

        let mut releases: Vec<Release> = rels
            .into_iter()
            .filter(|r| !r.draft)
            .map(|r| Release {
                tag: r.tag_name,
                published: r.published_at.unwrap_or_default(),
                prerelease: r.prerelease || r.upcoming_release,
                assets: match r.assets {
                    Assets::List(a) => a.into_iter().map(|a| Asset { name: a.name, url: a.browser_download_url, digest: a.digest }).collect(),
                    Assets::GitLab { links } => links
                        .into_iter()
                        .map(|l| Asset { name: l.name, url: l.direct_asset_url.unwrap_or(l.url), digest: None })
                        .collect(),
                },
            })
            .collect();
        // A API não garante a ordem (o rpcs3-binaries-win devolve um build de 2021 primeiro).
        releases.sort_by(|a, b| b.published.cmp(&a.published));
        Ok(releases)
    }

    /// Último estável e, se for mais novo que ele, último pré-lançamento. Com `prerelease`, o
    /// pré-lançamento mais novo conta como estável (apps que só publicam pré-lançamentos).
    pub fn latest(&self, filter: &str, prerelease: bool, token: &str) -> Result<Latest, String> {
        let filter = match filter.trim() {
            "" => None,
            f => Some(Regex::new(&format!("(?i){f}")).map_err(|e| format!("{}: {e}", tr("invalid filter", "filtro inválido", "filtro inválido")))?),
        };
        let releases = self.releases(token)?;
        if releases.is_empty() {
            return Err(tr("the repository has no releases", "el repositorio no tiene releases", "o repositório não tem releases").into());
        }
        let mut out = Latest::default();
        for r in releases {
            let Some(asset) = pick_asset(&r.assets, filter.as_ref()) else { continue };
            let found = (version(&r), asset);
            if r.prerelease && !prerelease {
                // Só os vistos antes do estável chegam aqui: são mais novos que ele.
                out.pre.get_or_insert(found);
            } else {
                out.stable = Some(found);
                break;
            }
        }
        if out.stable.is_none() && out.pre.is_none() {
            return Err(tr("no release has a .zip, .7z or .exe for Windows; adjust the filter", "ningún release tiene .zip, .7z o .exe para Windows; ajusta el filtro", "nenhum release tem .zip, .7z ou .exe para Windows; ajuste o filtro").into());
        }
        Ok(out)
    }
}

/// (versão, arquivo) de cada canal.
#[derive(Clone, Debug, Default)]
pub struct Latest {
    pub stable: Option<(String, Asset)>,
    pub pre: Option<(String, Asset)>,
}

/// Tags fixas ("continuous", "nightly") não mudam entre builds: a data de publicação entra na versão.
fn version(r: &Release) -> String {
    if r.tag.chars().any(|c| c.is_ascii_digit()) { r.tag.clone() } else { format!("{} ({})", r.tag, r.published) }
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent("Obtainer")
        // Links de download vêm da API e podem apontar para http://; vale também para redirecionamentos.
        .https_only(true)
        .timeout_per_read(Some(Duration::from_secs(30)))
        // O padrão do ureq é rustls (pânico, não está compilado) com a lista de certificados embutida,
        // que recusa servidores como git.eden-emu.dev. Usa o TLS e os certificados do próprio Windows.
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// Com filtro, o primeiro arquivo cujo nome casa. Sem filtro, o .zip/.7z/.exe que mais parece Windows x64 portátil.
pub fn pick_asset(assets: &[Asset], filter: Option<&Regex>) -> Option<Asset> {
    if let Some(f) = filter {
        return assets.iter().find(|a| f.is_match(&a.name)).cloned();
    }
    // ponytail: heurística por palavras no nome; o filtro do usuário cobre os casos que ela errar.
    let score = |name: &str| -> Option<i32> {
        let n = name.to_lowercase();
        // Zip vence 7z e exe no empate (extrai mais rápido; exe solto às vezes é instalador).
        let mut s = match n.rsplit('.').next() {
            Some("zip") => 1,
            Some("7z" | "exe") => 0,
            _ => return None,
        };
        // "x86_64" viraria "x86" + "64" e contaria como 32 bits.
        let n = n.replace("x86_64", "x64").replace("x86-64", "x64");
        for w in n.split(|c: char| !c.is_ascii_alphanumeric()) {
            s += match w {
                "linux" | "mac" | "macos" | "darwin" | "osx" | "apple" | "android" | "ios" | "arm" | "arm64"
                | "aarch64" | "armv7" | "setup" | "installer" | "install" | "debug" | "symbols" | "pdb" | "src"
                | "source" => return None,
                "windows" | "win" | "win64" | "msvc" => 10,
                "win32" | "x86" | "i686" | "i386" | "32bit" => -3,
                "x64" | "amd64" | "64bit" => 3,
                "portable" => 5,
                _ => 0,
            };
        }
        Some(s)
    };
    // max_by_key devolve o último empate; rev() faz o primeiro da lista vencer.
    assets.iter().rev().filter_map(|a| Some((score(&a.name)?, a))).max_by_key(|(s, _)| *s).map(|(_, a)| a.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets(names: &[&str]) -> Vec<Asset> {
        names.iter().map(|n| Asset { name: n.to_string(), url: String::new(), digest: None }).collect()
    }

    #[test]
    fn recusa_http() {
        let e = agent().get("http://127.0.0.1:9/app.zip").call().unwrap_err();
        assert!(matches!(e, ureq::Error::RequireHttpsOnly(_)), "{e:?}");
    }

    fn pick(names: &[&str]) -> Option<String> {
        pick_asset(&assets(names), None).map(|a| a.name)
    }

    #[test]
    fn entende_links() {
        let r = Repo::parse("https://github.com/sharkdp/fd/releases/tag/v10.2.0").unwrap();
        assert_eq!((r.kind, r.path.as_str(), r.name()), (Kind::GitHub, "sharkdp/fd", "fd"));
        let r = Repo::parse("gitlab.com/grupo/sub/projeto/-/releases").unwrap();
        assert_eq!((r.kind, r.path.as_str()), (Kind::GitLab, "grupo/sub/projeto"));
        let r = Repo::parse("https://codeberg.org/dono/app.git").unwrap();
        assert_eq!((r.kind, r.host.as_str(), r.path.as_str()), (Kind::Gitea, "codeberg.org", "dono/app"));
        assert!(Repo::parse("https://github.com/sharkdp").is_err());
    }

    #[test]
    fn escolhe_arquivo_windows() {
        let fd = [
            "fd-v10.2.0-aarch64-pc-windows-msvc.zip",
            "fd-v10.2.0-x86_64-apple-darwin.tar.gz",
            "fd-v10.2.0-i686-pc-windows-msvc.zip",
            "fd-v10.2.0-x86_64-pc-windows-msvc.zip",
            "fd-v10.2.0-x86_64-unknown-linux-gnu.tar.gz",
        ];
        assert_eq!(pick(&fd).unwrap(), "fd-v10.2.0-x86_64-pc-windows-msvc.zip");
        assert_eq!(pick(&["App-Setup-1.2.exe", "App-1.2-portable.zip", "App-1.2.dmg"]).unwrap(), "App-1.2-portable.zip");
        assert_eq!(pick(&["tool_linux", "tool_macos", "tool.exe"]).unwrap(), "tool.exe");
        assert_eq!(pick(&["a-win32.zip", "a-win64.zip"]).unwrap(), "a-win64.zip");
        assert_eq!(pick(&["app.AppImage", "app.tar.gz", "SHA256SUMS"]), None);
        let pcsx2 = ["pcsx2-v2.8.2-windows-x64-installer.exe", "pcsx2-v2.8.2-windows-x64-Qt-symbols.7z", "pcsx2-v2.8.2-windows-x64-Qt.7z"];
        assert_eq!(pick(&pcsx2).unwrap(), "pcsx2-v2.8.2-windows-x64-Qt.7z");
        assert_eq!(pick(&["windows-arm64-latest.zip", "windows-latest.7z", "windows-latest.zip"]).unwrap(), "windows-latest.zip");
        let only_exe = Regex::new("(?i)\\.exe$").unwrap();
        assert_eq!(pick_asset(&assets(&["a.zip", "a.exe"]), Some(&only_exe)).unwrap().name, "a.exe");
    }

    /// Rede real: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn consulta_servicos_reais() {
        let (tag, asset) = Repo::parse("https://github.com/sharkdp/fd").unwrap().latest("", false, "").unwrap().stable.unwrap();
        assert!(asset.name.contains("x86_64-pc-windows") && asset.name.contains(&tag), "{tag} {asset:?}");
        for url in ["https://gitlab.com/gitlab-org/gitlab-runner", "https://codeberg.org/forgejo/forgejo"] {
            let releases = Repo::parse(url).unwrap().releases("").unwrap();
            assert!(!releases.is_empty() && !releases[0].tag.is_empty(), "{url}");
        }
        // Forgejo próprio, certificado que a lista embutida do ureq recusava.
        let (tag, asset) = Repo::parse("https://git.eden-emu.dev/eden-emu/eden").unwrap().latest("", false, "").unwrap().stable.unwrap();
        println!("eden: {tag} {}", asset.name);
        let n = asset.name.to_lowercase();
        assert!(n.contains("win") && !n.contains("arm"), "{tag} {asset:?}");
        // Tag fixa "continuous": a versão precisa mudar a cada build.
        let (v, asset) = Repo::parse("https://github.com/Vita3K/Vita3K").unwrap().latest("", false, "").unwrap().stable.unwrap();
        assert!(v.starts_with("continuous (20") && asset.name == "windows-latest.zip", "{v} {asset:?}");
        // Forgejo com o repositório em "projects/Ryubing".
        let (_, asset) = Repo::parse("https://git.ryujinx.app/projects/Ryubing").unwrap().latest("", false, "").unwrap().stable.unwrap();
        // PCSX2 publica nightlies depois do estável: os dois canais aparecem, o pré mais novo.
        let l = Repo::parse("https://github.com/PCSX2/pcsx2").unwrap().latest("", false, "").unwrap();
        let (stable, pre) = (l.stable.unwrap(), l.pre.unwrap());
        assert!(stable.0 != pre.0 && pre.1.name.ends_with("Qt.7z"), "{stable:?} {pre:?}");
        assert!(asset.name.to_lowercase().contains("win"), "{asset:?}");
    }
}
