use super::*;

#[test]
fn only_bare_ascii_official_subdomains_are_routes() {
    for name in [
        "",
        ".",
        "onekvm.org",
        "onekvm.org.",
        ".onekvm.org",
        "a..onekvm.org",
        "xonekvm.org",
        "a.onekvm.org.invalid",
        "127.0.0.1",
        "[::1]",
        "https://a.onekvm.org",
        "wss://a.onekvm.org",
        "user@a.onekvm.org",
        "a.onekvm.org:443",
        "a.onekvm.org/path",
        "a.onekvm.org?next=x",
        "a.onekvm.org#f",
        "*.onekvm.org",
        "a*.onekvm.org",
        "a.onekvm.org..",
        "-a.onekvm.org",
        "a-.onekvm.org",
        "a_b.onekvm.org",
        "x..a.onekvm.org",
        "a.onekvm.org,b.onekvm.org",
        "a.onekvm.org b.onekvm.org",
        " a.onekvm.org",
        "a.onekvm.org\n",
        "a.onekvm.org\0",
        "a。onekvm.org",
        "a.oneKvm.org",
        "a%2eonekvm.org",
        "a\\b.onekvm.org",
        "χ.onekvm.org",
    ] {
        assert!(Host::parse(name).is_none(), "accepted {name:?}");
    }
    assert!(Host::parse(&format!("{}.onekvm.org", "x".repeat(64))).is_none());
    assert!(Host::parse(&format!("{}onekvm.org", "x.".repeat(122))).is_none());
    assert_eq!(
        Host::parse("WeSt-2.Cloud.OneKVM.ORG.").unwrap().as_str(),
        "west-2.cloud.onekvm.org"
    );
    assert_eq!(Host::parse("cloud.onekvm.org").unwrap(), Host::builtin());
}

#[test]
fn retries_demote_failures_without_favoring_wire_order_or_replacing_a_healthy_route() {
    let mut history = History::default();
    let names = (0..19)
        .map(|i| Host::parse(&format!("edge{i}.onekvm.org")).unwrap())
        .collect::<Vec<_>>();
    let first = history.order(None, names.clone());
    assert_eq!(first[0], Host::builtin());
    for host in &first {
        assert_eq!(&history.order(None, names.clone())[0], host);
        history.failed(host);
    }
    assert_eq!(history.order(None, names.clone()), first);
    let last = first.last().unwrap().clone();
    history.good = Some(last.clone());
    history.failed.remove(&last);
    assert_eq!(history.order(Some(Host::builtin()), vec![])[0], last);
    let mut reversed = names;
    reversed.reverse();
    assert_eq!(history.order(None, reversed)[0], last);
}

#[tokio::test]
async fn hints_are_separate_non_authoritative_and_scoped_to_a_pinned_instance() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("official-endpoints-{}", rand::random::<u64>()));
    storage::prepare_directory(&dir).unwrap();
    let routes = Official::new(&dir, None);
    let http = Host::parse("a.onekvm.org").unwrap();
    let ws = Host::parse("b.onekvm.org").unwrap();
    assert!(!routes.accepts(" "));
    assert!(routes.accepts("one"));
    assert!(!routes.accepts("two"));
    routes.succeeded(Channel::Http, &http);
    routes.succeeded(Channel::Signaling, &ws);
    drop(routes);
    for channel in [Channel::Http, Channel::Signaling] {
        let hint = dir.join(channel.file());
        assert_eq!(
            fs::metadata(&hint).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let restored = Official::new(&dir, Some("one"));
        let expected = match channel {
            Channel::Http => &http,
            Channel::Signaling => &ws,
        };
        assert_eq!(&restored.preferred(channel), expected);
        assert!(restored.candidates(channel, false).await.is_empty());
        for instance in [None, Some("two")] {
            let other = Official::new(&dir, instance);
            assert_eq!(other.candidates(channel, false).await, [Host::builtin()]);
        }
    }
    for channel in [Channel::Http, Channel::Signaling] {
        fs::write(
            dir.join(channel.file()),
            r#"{"instance_id":"one","hostname":"evil.example.org"}"#,
        )
        .unwrap();
    }
    let tampered = Official::new(&dir, Some("one"));
    assert_eq!(
        tampered.candidates(Channel::Http, false).await,
        [Host::builtin()]
    );
    fs::remove_dir_all(dir).unwrap();
}
