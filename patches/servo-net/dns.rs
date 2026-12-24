/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Překlad jmen serverů s krátkou mezipamětí (úprava pro Ferrox).
//!
//! Servo se systému ptalo znovu pro každé spojení – když stránka stahuje 20 souborů z jednoho
//! serveru, je to 20 stejných dotazů. Tady se souběžné dotazy na stejné jméno spojí do jednoho a
//! odpověď se chvíli pamatuje.

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures::Future;
use hyper_util::client::legacy::connect::dns::Name;
use parking_lot::Mutex;
use tokio::sync::OnceCell;
use tower::Service;

/// Jak dlouho je odpověď čerstvá.
const FRESH: Duration = Duration::from_secs(60);
/// Do téhle doby se použije i starší odpověď, na pozadí se ale hned zjišťuje nová.
const USABLE: Duration = Duration::from_secs(5 * 60);
const MAX_NAMES: usize = 512;

struct Answer {
    asked: Instant,
    addresses: OnceCell<Vec<SocketAddr>>,
}

static ANSWERS: LazyLock<Mutex<HashMap<String, Arc<Answer>>>> = LazyLock::new(Default::default);

fn ask_again(name: &str) -> Arc<Answer> {
    let answer = Arc::new(Answer {
        asked: Instant::now(),
        addresses: OnceCell::new(),
    });
    let mut answers = ANSWERS.lock();
    if answers.len() >= MAX_NAMES {
        answers.retain(|_, answer| answer.asked.elapsed() < FRESH);
    }
    answers.insert(name.to_owned(), answer.clone());
    answer
}

async fn system_lookup(name: String) -> io::Result<Vec<SocketAddr>> {
    let addresses = tokio::task::spawn_blocking(move || {
        (name.as_str(), 0)
            .to_socket_addrs()
            .map(|addresses| addresses.collect::<Vec<_>>())
    })
    .await
    .map_err(io::Error::other)??;
    if addresses.is_empty() {
        return Err(io::Error::other("no addresses"));
    }
    Ok(addresses)
}

async fn resolve(name: String) -> io::Result<Vec<SocketAddr>> {
    let known = ANSWERS.lock().get(&name).cloned();
    if let Some(answer) = known {
        let age = answer.asked.elapsed();
        if age < FRESH {
            // hotová odpověď, nebo počkat na dotaz, který už běží
            return answer
                .addresses
                .get_or_try_init(|| system_lookup(name))
                .await
                .cloned();
        }
        if age < USABLE && let Some(addresses) = answer.addresses.get() {
            // starší odpověď použít hned a obnovit ji na pozadí
            let addresses = addresses.clone();
            tokio::spawn(async move {
                if let Ok(fresh) = system_lookup(name.clone()).await {
                    let _ = ask_again(&name).addresses.set(fresh);
                }
            });
            return Ok(addresses);
        }
    }
    let answer = ask_again(&name);
    let result = answer
        .addresses
        .get_or_try_init(|| system_lookup(name.clone()))
        .await
        .cloned();
    if result.is_err() {
        // chybu si nepamatovat (třeba se mezitím připojí Wi-Fi)
        forget(&name);
    }
    result
}

/// Jen zjistí adresu dopředu.
pub(crate) async fn resolve_only(name: String) {
    let _ = resolve(name).await;
}

/// Zapomene odpověď pro jméno (nepodařilo se připojit).
pub(crate) fn forget(name: &str) {
    ANSWERS.lock().remove(name);
}

#[derive(Clone)]
pub struct CachingResolver;

impl Service<Name> for CachingResolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        let name = name.as_str().to_ascii_lowercase();
        Box::pin(async move { resolve(name).await.map(Vec::into_iter) })
    }
}
