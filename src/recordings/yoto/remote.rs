use super::*;
#[cfg(test)]
mod tests;
use artwork::Images;
use reqwest::{Client as Http, RequestBuilder};

// Scratch images have no system trust store. Use the bundled Mozilla roots,
// fixed endpoints, no ambient proxy, no redirects and no automatic POST retry.
fn http() -> Result<Http> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| upstream())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Http::builder()
        .tls_backend_preconfigured(tls)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| upstream())
}
async fn send(req: RequestBuilder) -> Result<Value> {
    decode(req.send().await.map_err(|_| upstream())?).await
}
async fn decode(mut response: reqwest::Response) -> Result<Value> {
    if !response.status().is_success() {
        return Err(upstream());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| upstream())? {
        if body.len() + chunk.len() > 4 << 20 {
            return Err(upstream());
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| upstream())
}
pub(super) async fn exchange(s: &Settings, code: &str, verifier: &str) -> Result<String> {
    let reply = send(http()?.post(format!("{LOGIN}/oauth/token")).form(&[
        ("grant_type", "authorization_code"),
        ("client_id", s.client_id.as_str()),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", &format!("{}/recordings/yoto", s.origin)),
    ]))
    .await
    .map_err(|_| expired())?;
    reply["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(expired)
}

pub(super) struct Yoto {
    http: Http,
    token: String,
    base: String,
}

fn chapters(card: &Value) -> Result<&Vec<Value>> {
    card["content"]["chapters"].as_array().ok_or_else(changed)
}
fn id(card: &Value) -> Result<&str> {
    card["cardId"]
        .as_str()
        .filter(|s| safe_id(s))
        .ok_or_else(changed)
}
fn key(track: &Recording) -> &str {
    &track.id[2..14]
}

// Compare the managed fields only. Yoto adds defaults and timestamps. Include
// the entire ordering and capabilities, but never persist a second copy of URLs.
fn fingerprint(card: &Value) -> Result<String> {
    if card["title"] != "Dad"
        || card["deleted"] == true
        || card["content"]["playbackType"] != "linear"
    {
        return Err(changed());
    }
    let mut parts = vec![];
    for c in chapters(card)? {
        let tracks = c["tracks"]
            .as_array()
            .filter(|t| t.len() == 1)
            .ok_or_else(changed)?;
        let t = &tracks[0];
        if t["type"] != "stream"
            || t["format"] != "mp3"
            || t["title"] != c["title"]
            || t["key"] != c["key"]
        {
            return Err(changed());
        }
        parts.push(json!([
            c["key"],
            c["title"],
            c["display"]["icon16x16"],
            t["display"]["icon16x16"],
            t["trackUrl"]
        ]));
    }
    Ok(digest(
        json!([card["metadata"]["cover"]["imageL"], parts]).to_string(),
    ))
}

#[derive(Default)]
struct Art {
    cover: Option<String>,
    icons: HashMap<String, String>,
}
fn draft(p: &Playlist, origin: &str, current: Option<&Value>, art: Art) -> Value {
    let mut content = current
        .map(|v| v["content"].clone())
        .unwrap_or_else(|| json!({"config":{"resumeTimeout":2592000},"playbackType":"linear"}));
    let mut metadata = current
        .map(|v| v["metadata"].clone())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if let Some(url) = art.cover {
        metadata["cover"] = json!({"imageL":url})
    }
    let mut chapters = vec![];
    for (i, t) in p.tracks.iter().enumerate() {
        let k = key(t);
        let original = content["chapters"]
            .as_array()
            .and_then(|cs| cs.iter().find(|c| c["key"] == k));
        let icon = art
            .icons
            .get(&t.id)
            .map(String::as_str)
            .or_else(|| original?["display"]["icon16x16"].as_str());
        let display = json!({"icon16x16":icon});
        let label = (i + 1).to_string();
        let seconds = t.seconds.unwrap_or(0);
        let track = json!({"title":t.title,"key":k,"display":display,"overlayLabel":label,"duration":seconds,
            "fileSize":t.bytes,"type":"stream","format":"mp3","trackUrl":format!("{origin}/listen/{}.mp3",t.link)});
        chapters.push(
            json!({"key":k,"title":t.title,"overlayLabel":label,"display":display,
            "duration":seconds,"fileSize":t.bytes,"tracks":[track]}),
        );
    }
    content["chapters"] = chapters.into();
    metadata["media"] = json!({"duration":p.tracks.iter().map(|t|u64::from(t.seconds.unwrap_or(0))).sum::<u64>(),
        "fileSize":p.tracks.iter().map(|t|t.bytes).sum::<u64>()});
    let mut body = json!({"title":"Dad","content":content,"metadata":metadata});
    if let Some(card) = current {
        body["cardId"] = card["cardId"].clone()
    }
    body
}

impl Yoto {
    pub(super) fn new(token: String) -> Result<Self> {
        Ok(Self {
            http: http()?,
            token,
            base: API.to_owned(),
        })
    }
    async fn get(&self, path: &str) -> Result<Value> {
        send(
            self.http
                .get(format!("{}{path}", self.base))
                .bearer_auth(&self.token),
        )
        .await
    }
    async fn card(&self, cid: &str) -> Result<Value> {
        if !safe_id(cid) {
            return Err(changed());
        }
        let mut reply = self.get(&format!("/content/{cid}")).await?;
        let card = reply["card"].take();
        if id(&card)? != cid {
            return Err(changed());
        }
        Ok(card)
    }
    async fn images(&self, files: Images) -> Result<Art> {
        let mut art = Art::default();
        if let Some(data) = files.cover {
            let path = "/media/coverImage/user/me/upload?autoconvert=true&coverType=default&filename=cover.jpg";
            let reply = send(
                self.http
                    .post(format!("{}{path}", self.base))
                    .bearer_auth(&self.token)
                    .header("Content-Type", "image/jpeg")
                    .body(data),
            )
            .await?;
            art.cover = Some(
                reply["coverImage"]["mediaUrl"]
                    .as_str()
                    .filter(|s| s.starts_with("https://"))
                    .ok_or_else(upstream)?
                    .to_owned(),
            );
        }
        for (key, data) in files.icons {
            let reply = send(
                self.http
                    .post(format!(
                        "{}/media/displayIcons/user/me/upload?autoConvert=false&filename=icon.png",
                        self.base
                    ))
                    .bearer_auth(&self.token)
                    .header("Content-Type", "image/png")
                    .body(data),
            )
            .await?;
            let media = reply["displayIcon"]["mediaId"]
                .as_str()
                .filter(|s| safe_id(s))
                .ok_or_else(upstream)?;
            art.icons.insert(key, format!("yoto:#{media}"));
        }
        Ok(art)
    }
    async fn current(&self, link: Option<&Binding>) -> Result<Option<Value>> {
        let mine = self.get("/content/mine").await?;
        let cards = mine["cards"].as_array().ok_or_else(upstream)?;
        if let Some(cid) = link.and_then(|b| b.card.as_deref()) {
            if !cards
                .iter()
                .any(|v| v["cardId"] == cid && v["deleted"] != true)
            {
                return Err(changed());
            }
            return self.card(cid).await.map(Some);
        }
        let mut dads = cards.iter().filter(|v| {
            v["deleted"] != true
                && v["title"]
                    .as_str()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("Dad"))
        });
        match (link, dads.next(), dads.next()) {
            (None, None, None) => Ok(None),
            // Recover an interrupted create only with an exact digest match.
            (Some(binding), Some(candidate), None) => {
                let card = self.card(id(candidate)?).await?;
                if binding.pending.as_deref() != Some(&fingerprint(&card)?) {
                    return Err(changed());
                }
                Ok(Some(card))
            }
            _ => Err(changed()),
        }
    }

    pub(super) async fn sync(
        &self,
        app: &App,
        s: &Settings,
        p: Playlist,
        files: Images,
    ) -> Result<&'static str> {
        let current = self.current(p.yoto.as_ref()).await?;
        let hash = current.as_ref().map(fingerprint).transpose()?;
        if let Some(link) = &p.yoto
            && link.applied != hash
            && link.pending != hash
        {
            return Err(changed());
        }
        // Check is read-only on Yoto, even when Dad has since been edited.
        if let Some(link) = &p.yoto
            && link.pending.is_some()
        {
            let write = Arc::new(permit(app)?);
            let mut data = (*app.recordings.load_full()).clone();
            let local = data
                .playlists
                .iter_mut()
                .find(|t| t.id == p.id && t.revision == p.revision && t.yoto == p.yoto)
                .ok_or_else(stale)?;
            let binding = local.yoto.as_mut().ok_or_else(stale)?;
            binding.card = Some(id(current.as_ref().ok_or_else(changed)?)?.to_owned());
            binding.reconcile(hash.ok_or_else(changed)?);
            persist(app, data, &write).await?;
            return Ok("checked");
        }
        let has_art = files.cover.is_some() || !files.icons.is_empty();
        let (files, previews) =
            tokio::task::spawn_blocking(move || files.previews().map(|previews| (files, previews)))
                .await
                .map_err(unavailable)??;
        let art = self.images(files).await?;
        let body = draft(&p, &s.origin, current.as_ref(), art);
        let desired = fingerprint(&body)?;
        // Serialize only the write and readback, never the user's login.
        let write = Arc::new(permit(app)?);
        let mut data = (*app.recordings.load_full()).clone();
        let index = data
            .playlists
            .iter()
            .position(|t| t.id == p.id && t.revision == p.revision && t.yoto == p.yoto)
            .ok_or_else(stale)?;
        let mut binding = p.yoto.clone().unwrap_or_default();
        binding.card = current.as_ref().map(id).transpose()?.map(str::to_owned);
        if hash.as_ref() == Some(&desired) {
            // The provider can return the same media IDs for a repeat upload.
            if has_art {
                binding.previews.merge(previews);
                data.playlists[index].yoto = Some(binding);
                persist(app, data, &write).await?;
            }
            return Ok("verified");
        }
        if has_art && self.current(p.yoto.as_ref()).await? != current {
            return Err(changed());
        }
        // Persist intent first. A timeout or crash after POST cannot authorize
        // another create. The next sync must reconcile the exact remote state.
        binding.pending = Some(desired.clone());
        binding.pending_previews = previews;
        data.playlists[index].yoto = Some(binding);
        persist(app, data.clone(), &write).await?;
        let response = self
            .http
            .post(format!("{}/content", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(|_| upstream())?;
        // Only explicit refusals prove this write didn't happen. Preserve
        // the journal on transport failures, 408, 5xx or an invalid reply.
        if matches!(response.status().as_u16(), 400 | 401 | 403 | 422 | 429) {
            data.playlists[index].yoto = p.yoto;
            persist(app, data, &write).await?;
            return Err(Error::coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "yoto_rejected",
                "Yoto declined the playlist. Sign in again to retry.",
            ));
        }
        let saved = decode(response).await?;
        let cid = id(&saved["card"])?;
        if let Some(old) = current
            && id(&old)? != cid
        {
            return Err(changed());
        }
        if hash.is_none() {
            // Keep the new ID even when verification is interrupted. A later
            // check must still prove ownership and match the intended digest.
            let binding = data.playlists[index].yoto.as_mut().ok_or_else(stale)?;
            binding.card = Some(cid.to_owned());
            persist(app, data.clone(), &write).await?;
        }
        let actual = self.card(cid).await?;
        if fingerprint(&actual)? != desired {
            return Err(changed());
        }
        data.playlists[index]
            .yoto
            .as_mut()
            .ok_or_else(stale)?
            .reconcile(desired);
        persist(app, data, &write).await?;
        Ok(if hash.is_none() { "created" } else { "updated" })
    }
}
async fn persist(
    app: &App,
    data: Collection,
    write: &Arc<tokio::sync::OwnedSemaphorePermit>,
) -> Result<()> {
    // Keep the writer permit until the atomic publish finishes, even if
    // the request times out or the browser disconnects.
    let permit = write.clone();
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        data.publish(&app, None)
    })
    .await
    .map_err(unavailable)?
}
