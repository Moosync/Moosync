use std::time::{Duration, Instant};

use crate::{
    crypto::random_secret,
    pairing::{PairingLink, PairingOffer},
};

#[test]
fn link_round_trips_with_special_characters_in_name() {
    let link = PairingLink {
        host: "192.168.1.42".parse().unwrap(),
        port: 47616,
        device_id: "abc-123".to_string(),
        device_name: "Param's Mac & more".to_string(),
        secret: random_secret(),
    };
    let uri = link.to_uri();

    assert!(PairingLink::is_pairing_link(&uri));
    assert_eq!(PairingLink::parse(&uri).unwrap(), link);
}

#[test]
fn rejects_public_hosts_and_foreign_links() {
    let mut link = PairingLink {
        host: "8.8.8.8".parse().unwrap(),
        port: 1,
        device_id: "x".to_string(),
        device_name: "y".to_string(),
        secret: random_secret(),
    };
    assert!(PairingLink::parse(&link.to_uri()).is_err());

    link.host = "10.0.0.2".parse().unwrap();
    let wrong_path = link.to_uri().replace("/pair?", "/other?");
    assert!(PairingLink::parse(&wrong_path).is_err());
    assert!(PairingLink::parse("https://example.com/pair?h=10.0.0.2").is_err());
    assert!(!PairingLink::is_pairing_link("moosync://oauth/callback"));
}

#[test]
fn rejects_missing_secret() {
    let uri = "moosync://lan-sync/pair?h=10.0.0.2&p=10&id=a&n=b&s=1234";
    assert!(PairingLink::parse(uri).is_err());
}

#[test]
fn offer_expiry() {
    let mut offer = PairingOffer::new(random_secret());
    assert!(offer.is_valid());
    offer.expires_at = Instant::now() - Duration::from_secs(1);
    assert!(!offer.is_valid());
}
