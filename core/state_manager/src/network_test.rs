#[cfg(not(target_os = "android"))]
use rstest::rstest;
#[cfg(not(target_os = "android"))]
use tracing_test::traced_test;

#[cfg(not(target_os = "android"))]
use crate::network::{
    NetworkStatusProvider, RouteProbeResult, SystemNetworkStatusProvider, resolve_route_probes,
};

#[cfg(not(target_os = "android"))]
#[rstest]
#[case(RouteProbeResult::Routable, RouteProbeResult::Routable, true)]
#[case(RouteProbeResult::Routable, RouteProbeResult::Unreachable, true)]
#[case(RouteProbeResult::Unreachable, RouteProbeResult::Routable, true)]
#[case(RouteProbeResult::Unreachable, RouteProbeResult::Unreachable, false)]
#[case(RouteProbeResult::Unavailable, RouteProbeResult::Unreachable, true)]
#[case(RouteProbeResult::Unreachable, RouteProbeResult::Unavailable, true)]
#[case(RouteProbeResult::Unavailable, RouteProbeResult::Unavailable, true)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_route_probes(
    #[case] ipv4: RouteProbeResult,
    #[case] ipv6: RouteProbeResult,
    #[case] expected: bool,
) {
    let is_online = resolve_route_probes(ipv4, ipv6);

    assert_eq!(is_online, expected);
}

#[cfg(not(target_os = "android"))]
#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_system_network_status_provider_does_not_panic() {
    let provider = SystemNetworkStatusProvider::new();

    let _ = provider.is_online();
}
