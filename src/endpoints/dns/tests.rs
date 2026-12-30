use super::*;

fn packet(records: &[(&[u8], u32, &[u8])]) -> Vec<u8> {
    let mut wire = vec![
        0xab,
        0xcd,
        0x81,
        0x80,
        0,
        1,
        0,
        records.len() as u8,
        0,
        0,
        0,
        0,
    ];
    wire.extend(b"\x0ccloud-access\x06OneKVM\x03org\0\0\x10\0\x01");
    for (name, ttl, txt) in records {
        wire.extend(*name);
        wire.extend(b"\0\x10\0\x01");
        wire.extend(ttl.to_be_bytes());
        wire.extend((txt.len() as u16).to_be_bytes());
        wire.extend(*txt);
    }
    wire
}

#[test]
fn each_txt_rr_supplies_one_hostname_and_the_shortest_valid_ttl_wins() {
    let owner = &b"\xc0\x0c"[..];
    let data = packet(&[
        (owner, 300, b"\x10cloud.onekvm.org"),
        (owner, 140, b"\x05WeSt.\x04Onek\x07vm.ORG."),
        (owner, 90, b"\x0fwest.onekvm.org"),
        (owner, 2, b"\x05east.\x04oops"),
        (owner, 1, b"\xffwest.onekvm.org"),
        (owner, 1, b"\x10west.onekvm.org \x10cloud.onekvm.org"),
        (b"\x03dev\xc0\x19", 1, b"\x0feast.onekvm.org"),
        (b"\x0ccloud-access\xc0\x19", 200, b"\x0feast.onekvm.org"),
    ]);
    let result = parse(&data).unwrap();
    assert_eq!(result.ttl, Duration::from_secs(90));
    assert_eq!(
        result.names.iter().map(Host::as_str).collect::<Vec<_>>(),
        ["cloud.onekvm.org", "east.onekvm.org", "west.onekvm.org"]
    );
}

#[test]
fn invalid_wire_data_never_supplies_an_endpoint() {
    let valid = packet(&[(b"\xc0\x0c", 300, b"\x10cloud.onekvm.org")]);
    assert!(parse(&valid).is_some());
    for n in 0..valid.len() {
        assert!(parse(&valid[..n]).is_none(), "truncated after {n} bytes");
    }
    for (index, value) in [
        (2, 0x83),
        (2, 0x01),
        (3, 0x83),
        (5, 0),
        (13, b'b'),
        (38, 1),
        (41, 2),
        (44, 1),
        (46, 2),
    ] {
        let mut modified = valid.clone();
        modified[index] = value;
        assert!(parse(&modified).is_none(), "byte {index}");
    }
    for name in [
        b"\xc0\x29".as_slice(),
        b"\xc0\xff",
        b"\xc0\0",
        b"\x40",
        b"\x01a\xc0\x29",
    ] {
        assert!(parse(&packet(&[(name, 60, b"\x10cloud.onekvm.org")])).is_none());
    }
    for invalid in [
        b"".as_slice(),
        b"\0",
        b"\x01\xff",
        b"\x07foo",
        b"\x0fnot.example.com",
    ] {
        assert!(parse(&packet(&[(b"\xc0\x0c", 1, invalid)])).is_none());
    }
    assert!(parse(&packet(&[])).is_none());
}

#[test]
fn missing_txt_backs_off_and_positive_answers_restore_ttl_refresh() {
    let now = Instant::now();
    let mut cache = Cache {
        names: vec![],
        published: None,
        unsaved: false,
        retry: RETRY,
        refresh_at: now,
        busy: true,
    };
    for seconds in [10, 20, 40, 80, 160, 300, 300] {
        cache.update(None, now);
        assert_eq!(cache.refresh_at - now, Duration::from_secs(seconds));
        assert!(!cache.busy);
    }
    for (ttl, expected) in [(0, 1), (300, 300), (u32::MAX as u64, 3600)] {
        cache.update(
            Some(Records {
                names: vec![Host::builtin()],
                ttl: Duration::from_secs(ttl),
            }),
            now,
        );
        assert_eq!(cache.refresh_at - now, Duration::from_secs(expected));
        assert_eq!(cache.retry, RETRY);
    }
    cache.update(None, now);
    assert!(cache.names.is_empty());
}

#[tokio::test]
async fn one_resolver_call_serves_concurrent_waiters_without_blocking_the_executor() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("official-dns-{}", rand::random::<u64>()));
    storage::prepare_directory(&dir).unwrap();
    let mut resolver = Resolver::new(&dir);
    resolver.lookup = || {
        CALLS.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(50));
        Some(Records {
            names: vec![Host::builtin()],
            ttl: Duration::from_secs(30),
        })
    };
    resolver.refresh();
    assert!(resolver.cached().is_empty());
    let (a, b) = tokio::join!(resolver.alternatives(), resolver.alternatives());
    assert_eq!(a, b);
    assert_eq!(a, [Host::builtin()]);
    assert_eq!(resolver.alternatives().await, a);
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_late_lookup_cannot_undo_a_withdrawal_seen_by_another_process() {
    use crate::endpoints::{Channel, Official};
    let dir = std::env::temp_dir().join(format!("official-race-{}", rand::random::<u64>()));
    storage::prepare_directory(&dir).unwrap();
    let a = Host::parse("a.onekvm.org").unwrap();
    let b = Host::parse("b.onekvm.org").unwrap();
    let c = Host::parse("c.onekvm.org").unwrap();
    let pool = Official::new(&dir, Some("id"));
    let answer = |names| {
        Some(Records {
            names,
            ttl: Duration::from_secs(300),
        })
    };
    pool.0.dns.complete(answer(vec![a.clone()]));
    pool.succeeded(Channel::Http, &a);
    pool.succeeded(Channel::Signaling, &a);
    pool.0.dns.resolve(|| {
        let short = Official::new(&dir, Some("id"));
        short.0.dns.complete(answer(vec![b.clone()]));
        // The daemon can see the withdrawal before the short command
        // finishes validating B. A subsequent attempt must pick up B.
        assert!(!pool.permits(&a));
        assert_eq!(pool.preferred(Channel::Http), Host::builtin());
        short.succeeded(Channel::Http, &b);
        answer(vec![a.clone(), c.clone()])
    });
    assert_eq!(
        pool.candidates(Channel::Http, true).await,
        [b.clone(), Host::builtin()]
    );
    for current in [&pool, &Official::new(&dir, Some("id"))] {
        current.0.dns.complete(None);
        assert!(!current.permits(&a));
        assert!(!current.permits(&c));
        assert!(current.permits(&b));
        assert_eq!(
            current.candidates(Channel::Signaling, true).await,
            [b.clone(), Host::builtin()]
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_positive_update_retires_both_hints_even_during_later_dns_outages() {
    use crate::endpoints::{Channel, Official};
    let dir = std::env::temp_dir().join(format!("official-change-{}", rand::random::<u64>()));
    storage::prepare_directory(&dir).unwrap();
    let old = Host::parse("first.onekvm.org").unwrap();
    let new = Host::parse("next.onekvm.org").unwrap();
    let pool = Official::new(&dir, Some("id"));
    let answer = |names| {
        Some(Records {
            names,
            ttl: Duration::from_secs(300),
        })
    };
    pool.0.dns.complete(answer(vec![old.clone(), new.clone()]));
    for channel in [Channel::Http, Channel::Signaling] {
        pool.succeeded(channel, &old);
    }
    // Missing records preserve the previous working hint but cannot
    // promote the other, previously untried, TXT name.
    pool.0.dns.complete(None);
    assert_eq!(
        pool.candidates(Channel::Http, true).await,
        [old.clone(), Host::builtin()]
    );
    let short = Official::new(&dir, Some("id"));
    short.0.dns.complete(answer(vec![new.clone()]));
    short.succeeded(Channel::Http, &new);
    assert!(pool.candidates(Channel::Signaling, false).await.is_empty());
    pool.0.dns.complete(None);
    for current in [&pool, &Official::new(&dir, Some("id"))] {
        current.0.dns.complete(None);
        for channel in [Channel::Http, Channel::Signaling] {
            assert_eq!(
                current.candidates(channel, true).await,
                [new.clone(), Host::builtin()]
            );
        }
    }
    // Even a set containing just the built-in name is authoritative.
    pool.0.dns.complete(answer(vec![Host::builtin()]));
    pool.0.dns.complete(None);
    assert_eq!(
        pool.candidates(Channel::Http, true).await,
        [Host::builtin()]
    );
    fs::remove_dir_all(dir).unwrap();
}
