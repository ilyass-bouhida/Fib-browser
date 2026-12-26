//! Which new windows a page may open. Pure code: the app asks with what the
//! engine said about the request and what the person allowed.

/// What the engine reports about one `window.open` / `target=_blank`.
pub struct Request<'a> {
    /// The top-level page of the tab that asked (its first party).
    pub opener: &'a str,
    pub target: &'a str,
    /// The engine saw a click or a key behind it.
    pub user_initiated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Open,
    /// Nobody clicked: an ad or a page that opens windows by itself.
    NotByUser,
    /// A click, but to an address the lists or ad-redirect heuristics know as
    /// a popunder / click-hijack (e.g. rotating domains like `yk18962.expressof.com`).
    AdTarget,
}

/// `allowed`: the person allowed popups on the opener's site.
/// `shielded`: ad blocking is on there (its per-site exception relaxes the
/// list check too, not the click check). `listed`: the target matches a
/// popup/ad rule of the lists, asked only when it matters.
pub fn decide(request: &Request, allowed: bool, shielded: bool, listed: impl FnOnce() -> bool) -> Verdict {
    // Extension pages and the app's own pages open what they need: only a
    // web page is second-guessed.
    if !is_web(request.opener) || allowed {
        return Verdict::Open;
    }
    if !request.user_initiated {
        return Verdict::NotByUser;
    }
    if shielded && is_web(request.target) {
        if is_suspicious_ad_redirect(request.opener, request.target) || listed() {
            return Verdict::AdTarget;
        }
    }
    Verdict::Open
}

/// Detects cross-site popunder / click-hijack redirect targets that use
/// rotating disposable subdomains (like `yk18962.expressof.com`) or ad-tracker
/// redirect query parameters, while allowing legitimate auth/same-site popups.
pub fn is_suspicious_ad_redirect(opener: &str, target: &str) -> bool {
    let Some(ohost) = host_of(opener) else { return false };
    let Some(thost) = host_of(target) else { return false };
    let o_base = registrable(ohost);
    let t_base = registrable(thost);
    if o_base.eq_ignore_ascii_case(t_base) {
        return false;
    }
    // Never block well-known OAuth / payment / major legitimate destinations.
    const SAFE_BASES: [&str; 12] = [
        "google.com", "youtube.com", "youtu.be", "github.com", "microsoft.com",
        "live.com", "apple.com", "facebook.com", "twitter.com", "x.com",
        "paypal.com", "stripe.com",
    ];
    if SAFE_BASES.iter().any(|s| t_base.eq_ignore_ascii_case(s)) {
        return false;
    }

    // 1. Rotating disposable subdomain pattern (e.g., `yk18962.expressof.com`, `a49281.domain.com`):
    //    first label contains 3+ digits mixed with letters or 4+ digits total.
    if let Some(first_label) = thost.split('.').next()
        && thost.matches('.').count() >= 2
    {
        let digits = first_label.bytes().filter(|b| b.is_ascii_digit()).count();
        let letters = first_label.bytes().filter(|b| b.is_ascii_alphabetic()).count();
        if digits >= 4 || (digits >= 3 && letters >= 1 && first_label.len() <= 14) {
            return true;
        }
    }

    // 2. Classic ad-network / popunder redirect URL signatures.
    let lower = target.to_ascii_lowercase();
    const AD_MARKERS: [&str; 16] = [
        "zoneid=", "clickid=", "subid=", "aff_id=", "campaign_id=",
        "/afu.php", "/popunder", "/adclick", "/redirect?", "/redirect/",
        "/r.php?", "/trk/", "/click?", "popads", "propeller", "exoclick",
    ];
    if AD_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }

    // 3. Cross-site popup to a bare root or opaque random hash path on an
    //    unfamiliar domain while Aggressive mode is active.
    if crate::shield::is_aggressive() {
        let path = target.split("://").nth(1).and_then(|s| s.split_once('/')).map_or("", |(_, p)| p);
        let looks_opaque = path.is_empty()
            || path.starts_with('?')
            || (path.len() > 24 && !path.contains('/'));
        if looks_opaque {
            return true;
        }
    }

    false
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

fn registrable(host: &str) -> &str {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() >= 2 {
        let start = host.len() - parts[parts.len() - 1].len() - parts[parts.len() - 2].len() - 1;
        &host[start..]
    } else {
        host
    }
}

fn is_web(url: &str) -> bool {
    let lower = url.trim_start().get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/shield/popups.rs"]
#[rustfmt::skip]
mod tests;
