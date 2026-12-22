//! Compression Brotli préparée d'avance, et choix de la version à envoyer selon le navigateur.

use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, HeaderValue, Method, header},
    response::{IntoResponse, Response},
};
use brotli::enc::BrotliEncoderParams;

use crate::util::add_vary;

/// Compression la plus forte : lente, donc jamais faite pendant une requête.
pub const BEST: i32 = 11;

pub fn brotli(data: &[u8], quality: i32) -> Vec<u8> {
    let params = BrotliEncoderParams {
        quality,
        size_hint: data.len(),
        ..Default::default()
    };
    let mut out = Vec::with_capacity(data.len() / 4 + 64);
    brotli::BrotliCompress(&mut &data[..], &mut out, &params).expect("écriture en mémoire");
    out
}

/// Le navigateur accepte-t-il Brotli ? (`br;q=0` est un refus.)
pub fn accepts_br(h: &HeaderMap) -> bool {
    h.get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|item| {
            let mut parts = item.split(';').map(str::trim);
            parts.next().is_some_and(|n| n.eq_ignore_ascii_case("br"))
                && !parts.any(|p| {
                    p.strip_prefix("q=")
                        .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q <= 0.0))
                })
        })
}

/// Réponse 200 avec la version compressée si elle est prête et acceptée. Sinon la version
/// simple, que la compression à la volée du serveur peut encore alléger.
pub fn respond(method: &Method, h: &HeaderMap, raw: &Bytes, br: Option<&Bytes>) -> Response {
    let packed = br.filter(|_| accepts_br(h));
    let body = packed.unwrap_or(raw);
    let mut res = if *method == Method::HEAD {
        Body::empty().into_response()
    } else {
        Body::from(body.clone()).into_response()
    };
    let rh = res.headers_mut();
    rh.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
    if packed.is_some() {
        rh.insert(header::CONTENT_ENCODING, HeaderValue::from_static("br"));
    }
    if br.is_some() {
        add_vary(rh, "Accept-Encoding");
    }
    res
}
