// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! HTTP-level tests for HetznerCloudClient using mockito.

use cli_core::CliError;
use cli_providers::hetzner_cloud::HetznerCloudClient;

#[test]
fn get_servers_includes_bearer_header_and_decodes_list() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/servers")
        .match_header("Authorization", "Bearer test-token")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"servers":[{"id":1,"name":"a","status":"running","labels":{}}]}"#)
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let resp = client.list_servers().expect("list_servers should succeed");
    assert_eq!(resp.servers.len(), 1);
    assert_eq!(resp.servers[0].id, 1);
    m.assert();
}

#[test]
fn http_error_maps_to_cli_error_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/servers")
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"code":"unauthorized","message":"bad token"}}"#)
        .create();

    let client = HetznerCloudClient::new(server.url(), "wrong");
    let err = client.list_servers().unwrap_err();
    match err {
        CliError::Hetzner {
            status,
            code,
            message,
            ..
        } => {
            assert_eq!(status, 401);
            assert_eq!(code, "unauthorized");
            assert_eq!(message, "bad token");
        }
        other => panic!("expected Hetzner error, got {other:?}"),
    }
}

#[test]
fn create_server_posts_json_and_returns_id() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/servers")
        .match_header("Authorization", "Bearer test-token")
        .match_header("Content-Type", "application/json")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "name": "platform-1",
            "server_type": "cx22",
            "image": "ubuntu-24.04",
            "location": "nbg1",
            "start_after_create": true
        })))
        .with_status(201)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
              "server": {
                "id": 12345,
                "name": "platform-1",
                "status": "initializing",
                "labels": {"apprafter": "true"}
              },
              "root_password": "rootpw"
            }"#,
        )
        .create();

    use cli_providers::hetzner_cloud::ServerCreateRequest;
    use std::collections::BTreeMap;

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let mut labels = BTreeMap::new();
    labels.insert("apprafter".into(), "true".into());
    let req = ServerCreateRequest {
        name: "platform-1".into(),
        server_type: "cx22".into(),
        image: "ubuntu-24.04".into(),
        location: "nbg1".into(),
        labels,
        start_after_create: true,
        ssh_keys: None,
        networks: None,
        firewalls: None,
        user_data: None,
    };

    let resp = client.create_server(&req).expect("create_server");
    assert_eq!(resp.server.id, 12345);
    assert_eq!(resp.server.name, "platform-1");
    assert_eq!(resp.root_password.as_deref(), Some("rootpw"));
    m.assert();
}

#[test]
fn delete_server_returns_unit_on_success() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("DELETE", "/v1/servers/12345")
        .match_header("Authorization", "Bearer test-token")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"action":{"id":99,"status":"success"}}"#)
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    client.delete_server(12345).expect("delete_server");
    m.assert();
}

#[test]
fn delete_server_404_is_treated_as_already_gone() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/servers/99999")
        .with_status(404)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"code":"not_found","message":"server not found"}}"#)
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    // Idempotent delete: 404 is not an error from our perspective.
    client
        .delete_server(99999)
        .expect("delete should be idempotent");
}

#[test]
fn list_ssh_keys_returns_filtered_list() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/ssh_keys")
        .match_header("Authorization", "Bearer test-token")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"ssh_keys":[{"id":7,"name":"k1","public_key":"ssh-ed25519 AAAA","fingerprint":"a","labels":{"apprafter":"true"}}]}"#,
        )
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let resp = client.list_ssh_keys().expect("list_ssh_keys");
    assert_eq!(resp.ssh_keys.len(), 1);
    assert_eq!(resp.ssh_keys[0].id, 7);
    m.assert();
}

#[test]
fn create_ssh_key_posts_json_and_returns_id() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/ssh_keys")
        .match_header("Authorization", "Bearer test-token")
        .match_header("Content-Type", "application/json")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "name": "platform-1-key",
            "public_key": "ssh-ed25519 AAAA"
        })))
        .with_status(201)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"ssh_key":{"id":42,"name":"platform-1-key","public_key":"ssh-ed25519 AAAA","fingerprint":"f","labels":{"apprafter":"true"}}}"#,
        )
        .create();

    use cli_providers::hetzner_cloud::SshKeyCreateRequest;
    use std::collections::BTreeMap;

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let mut labels = BTreeMap::new();
    labels.insert("apprafter".into(), "true".into());
    let req = SshKeyCreateRequest {
        name: "platform-1-key".into(),
        public_key: "ssh-ed25519 AAAA".into(),
        labels,
    };
    let resp = client.create_ssh_key(&req).expect("create_ssh_key");
    assert_eq!(resp.ssh_key.id, 42);
    assert_eq!(resp.ssh_key.name, "platform-1-key");
    m.assert();
}

#[test]
fn delete_ssh_key_returns_unit_on_success() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("DELETE", "/v1/ssh_keys/42")
        .match_header("Authorization", "Bearer test-token")
        .with_status(204)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client.delete_ssh_key(42).expect("delete_ssh_key");
    m.assert();
}

#[test]
fn delete_ssh_key_404_is_treated_as_already_gone() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/ssh_keys/9999")
        .with_status(404)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"code":"not_found","message":"ssh key not found"}}"#)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .delete_ssh_key(9999)
        .expect("delete should be idempotent");
}

#[test]
fn list_networks_returns_filtered_list() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/networks")
        .match_header("Authorization", "Bearer test-token")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"networks":[{"id":11,"name":"n1","ip_range":"10.0.0.0/16","subnets":[],"labels":{"apprafter":"true"}}]}"#,
        )
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let resp = client.list_networks().expect("list_networks");
    assert_eq!(resp.networks.len(), 1);
    assert_eq!(resp.networks[0].id, 11);
    m.assert();
}

#[test]
fn create_network_posts_json_with_subnet_and_returns_id() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/networks")
        .match_header("Content-Type", "application/json")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "name": "platform-1-net",
            "ip_range": "10.0.0.0/16",
            "subnets": [{"type":"cloud","ip_range":"10.0.0.0/24","network_zone":"eu-central"}]
        })))
        .with_status(201)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"network":{"id":11,"name":"platform-1-net","ip_range":"10.0.0.0/16","subnets":[{"type":"cloud","ip_range":"10.0.0.0/24","network_zone":"eu-central"}],"labels":{"apprafter":"true"}}}"#,
        )
        .create();

    use cli_providers::hetzner_cloud::{NetworkCreateRequest, Subnet};
    use std::collections::BTreeMap;
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let mut labels = BTreeMap::new();
    labels.insert("apprafter".into(), "true".into());
    let req = NetworkCreateRequest {
        name: "platform-1-net".into(),
        ip_range: "10.0.0.0/16".into(),
        subnets: vec![Subnet {
            kind: "cloud".into(),
            ip_range: "10.0.0.0/24".into(),
            network_zone: "eu-central".into(),
        }],
        labels,
    };
    let resp = client.create_network(&req).expect("create_network");
    assert_eq!(resp.network.id, 11);
    m.assert();
}

#[test]
fn delete_network_returns_unit_on_success() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("DELETE", "/v1/networks/11")
        .with_status(204)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client.delete_network(11).expect("delete_network");
    m.assert();
}

#[test]
fn delete_network_404_is_treated_as_already_gone() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/networks/999")
        .with_status(404)
        .with_body(r#"{"error":{"code":"not_found","message":"x"}}"#)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .delete_network(999)
        .expect("delete_network is idempotent");
}

#[test]
fn list_firewalls_returns_filtered_list() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/firewalls")
        .with_status(200)
        .with_body(
            r#"{"firewalls":[{"id":21,"name":"f1","rules":[],"labels":{"apprafter":"true"}}]}"#,
        )
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let resp = client.list_firewalls().expect("list_firewalls");
    assert_eq!(resp.firewalls.len(), 1);
    assert_eq!(resp.firewalls[0].id, 21);
    m.assert();
}

#[test]
fn create_firewall_posts_json_with_rules_and_returns_id() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/firewalls")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "name": "platform-1-fw",
            "rules": [{
                "direction": "in",
                "port": "22",
                "protocol": "tcp",
                "source_ips": ["0.0.0.0/0", "::/0"]
            }]
        })))
        .with_status(201)
        .with_body(
            r#"{"firewall":{"id":21,"name":"platform-1-fw","rules":[{"direction":"in","port":"22","protocol":"tcp","source_ips":["0.0.0.0/0","::/0"],"destination_ips":[]}],"labels":{"apprafter":"true"}}}"#,
        )
        .create();

    use cli_providers::hetzner_cloud::{FirewallCreateRequest, FirewallRule};
    use std::collections::BTreeMap;
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let mut labels = BTreeMap::new();
    labels.insert("apprafter".into(), "true".into());
    let req = FirewallCreateRequest {
        name: "platform-1-fw".into(),
        rules: vec![FirewallRule {
            direction: "in".into(),
            port: Some("22".into()),
            protocol: "tcp".into(),
            source_ips: vec!["0.0.0.0/0".into(), "::/0".into()],
            destination_ips: vec![],
            description: None,
        }],
        labels,
    };
    let resp = client.create_firewall(&req).expect("create_firewall");
    assert_eq!(resp.firewall.id, 21);
    m.assert();
}

#[test]
fn remove_firewall_from_resources_posts_exact_payload_and_skips_empty() {
    use cli_providers::hetzner_cloud::{
        FirewallAppliedLabelSelector, FirewallAppliedServer, FirewallAppliedTo,
    };

    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/firewalls/21/actions/remove_from_resources")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "remove_from": [
                { "type": "server", "server": { "id": 42 } },
                { "type": "label_selector", "label_selector": { "selector": "apprafter=true" } }
            ]
        })))
        .with_status(201)
        .with_body(r#"{"actions":[{"id":1,"status":"success"}]}"#)
        .expect(1)
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .remove_firewall_from_resources(21, &[])
        .expect("empty slice should no-op");
    client
        .remove_firewall_from_resources(
            21,
            &[
                FirewallAppliedTo {
                    kind: "server".into(),
                    server: Some(FirewallAppliedServer { id: 42 }),
                    label_selector: None,
                },
                FirewallAppliedTo {
                    kind: "label_selector".into(),
                    server: None,
                    label_selector: Some(FirewallAppliedLabelSelector {
                        selector: "apprafter=true".into(),
                    }),
                },
                FirewallAppliedTo {
                    kind: "unknown".into(),
                    server: None,
                    label_selector: None,
                },
            ],
        )
        .expect("remove_firewall_from_resources");
    m.assert();
}

#[test]
fn remove_firewall_from_resources_treats_404_and_already_removed_as_ok() {
    use cli_providers::hetzner_cloud::{FirewallAppliedServer, FirewallAppliedTo};

    let entry = [FirewallAppliedTo {
        kind: "server".into(),
        server: Some(FirewallAppliedServer { id: 42 }),
        label_selector: None,
    }];

    for (status, body) in [
        (404, r#"{"error":{"code":"not_found","message":"gone"}}"#),
        (
            422,
            r#"{"error":{"code":"firewall_resource_not_found","message":"not attached"}}"#,
        ),
        (
            422,
            r#"{"error":{"code":"firewall_already_removed","message":"already removed"}}"#,
        ),
    ] {
        let mut server = mockito::Server::new();
        let m = server
            .mock("POST", "/v1/firewalls/21/actions/remove_from_resources")
            .with_status(status)
            .with_body(body)
            .expect(1)
            .create();
        let client = HetznerCloudClient::new(server.url(), "test-token");
        client
            .remove_firewall_from_resources(21, &entry)
            .unwrap_or_else(|e| panic!("expected idempotent Ok for {status} {body}, got {e:?}"));
        m.assert();
    }

    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/firewalls/21/actions/remove_from_resources")
        .with_status(422)
        .with_body(r#"{"error":{"code":"invalid_input","message":"bad resource"}}"#)
        .expect(1)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let err = client
        .remove_firewall_from_resources(21, &entry)
        .unwrap_err();
    match err {
        CliError::Hetzner { status, code, .. } => {
            assert_eq!(status, 422);
            assert_eq!(code, "invalid_input");
        }
        other => panic!("expected Hetzner error, got {other:?}"),
    }
    m.assert();
}

#[test]
fn delete_firewall_returns_unit_on_success() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("DELETE", "/v1/firewalls/21")
        .with_status(204)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client.delete_firewall(21).expect("delete_firewall");
    m.assert();
}

#[test]
fn delete_firewall_404_is_treated_as_already_gone() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/firewalls/999")
        .with_status(404)
        .with_body(r#"{"error":{"code":"not_found","message":"x"}}"#)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .delete_firewall(999)
        .expect("delete_firewall idempotent");
}

#[test]
fn delete_firewall_retries_on_resource_in_use() {
    // Hetzner returns 422 `resource_in_use` for ~1-15 seconds after
    // an associated server is deleted (firewall.applied_to is
    // reaped asynchronously). The client must retry until the
    // attachment is dropped, otherwise destroy() falls over and
    // leaves residual state. Sequenced mocks: first DELETE returns
    // 422, second returns 204 — retry should succeed.
    let mut server = mockito::Server::new();
    let _attempt_1 = server
        .mock("DELETE", "/v1/firewalls/21")
        .with_status(422)
        .with_body(
            r#"{"error":{"code":"resource_in_use","message":"firewall with ID 21 is still in use"}}"#,
        )
        .expect(1)
        .create();
    let _attempt_2 = server
        .mock("DELETE", "/v1/firewalls/21")
        .with_status(204)
        .expect(1)
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .delete_firewall(21)
        .expect("delete_firewall retries past resource_in_use");
}

#[test]
fn delete_network_retries_on_resource_in_use() {
    // Same shape as the firewall retry — network.servers gets
    // reaped on its own clock after server delete.
    let mut server = mockito::Server::new();
    let _attempt_1 = server
        .mock("DELETE", "/v1/networks/11")
        .with_status(422)
        .with_body(
            r#"{"error":{"code":"resource_in_use","message":"network with ID 11 has attached resources"}}"#,
        )
        .expect(1)
        .create();
    let _attempt_2 = server
        .mock("DELETE", "/v1/networks/11")
        .with_status(204)
        .expect(1)
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .delete_network(11)
        .expect("delete_network retries past resource_in_use");
}

#[test]
fn delete_firewall_propagates_non_retriable_errors_immediately() {
    // Non-resource_in_use errors should NOT trigger the retry loop
    // — they are permanent failures. The test mocks a single 401
    // and expects exactly one call.
    let mut server = mockito::Server::new();
    let m = server
        .mock("DELETE", "/v1/firewalls/21")
        .with_status(401)
        .with_body(r#"{"error":{"code":"unauthorized","message":"bad token"}}"#)
        .expect(1)
        .create();

    let client = HetznerCloudClient::new(server.url(), "wrong");
    let err = client.delete_firewall(21).unwrap_err();
    match err {
        CliError::Hetzner { status, code, .. } => {
            assert_eq!(status, 401);
            assert_eq!(code, "unauthorized");
        }
        other => panic!("expected Hetzner error, got {other:?}"),
    }
    m.assert();
}

#[test]
fn list_floating_ips_returns_filtered_list() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/floating_ips")
        .with_status(200)
        .with_body(
            r#"{"floating_ips":[{"id":31,"type":"ipv4","ip":"1.2.3.4","name":"egress","server":42,"home_location":{"name":"nbg1"},"labels":{"apprafter":"true"}}]}"#,
        )
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let resp = client.list_floating_ips().expect("list_floating_ips");
    assert_eq!(resp.floating_ips.len(), 1);
    assert_eq!(resp.floating_ips[0].id, 31);
    m.assert();
}

#[test]
fn create_floating_ip_posts_json_with_server_and_returns_id() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("POST", "/v1/floating_ips")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "type": "ipv4",
            "home_location": "nbg1",
            "server": 42,
            "name": "platform-1-egress"
        })))
        .with_status(201)
        .with_body(
            r#"{"floating_ip":{"id":31,"type":"ipv4","ip":"1.2.3.4","name":"platform-1-egress","server":42,"home_location":{"name":"nbg1"},"labels":{"apprafter":"true"}}}"#,
        )
        .create();

    use cli_providers::hetzner_cloud::FloatingIpCreateRequest;
    use std::collections::BTreeMap;
    let client = HetznerCloudClient::new(server.url(), "test-token");
    let mut labels = BTreeMap::new();
    labels.insert("apprafter".into(), "true".into());
    let req = FloatingIpCreateRequest {
        kind: "ipv4".into(),
        home_location: "nbg1".into(),
        server: Some(42),
        name: Some("platform-1-egress".into()),
        labels,
    };
    let resp = client.create_floating_ip(&req).expect("create_floating_ip");
    assert_eq!(resp.floating_ip.id, 31);
    assert_eq!(resp.floating_ip.ip, "1.2.3.4");
    m.assert();
}

#[test]
fn delete_floating_ip_returns_unit_on_success() {
    // Since v0.1.66 delete_floating_ip POSTs unassign first
    // (idempotent, treats `not assigned` as success) then DELETEs.
    let mut server = mockito::Server::new();
    let _unassign = server
        .mock("POST", "/v1/floating_ips/31/actions/unassign")
        .with_status(201)
        .with_body(r#"{"action":{"id":1,"status":"success"}}"#)
        .create();
    let m = server
        .mock("DELETE", "/v1/floating_ips/31")
        .with_status(204)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client.delete_floating_ip(31).expect("delete_floating_ip");
    m.assert();
}

#[test]
fn delete_floating_ip_404_is_treated_as_already_gone() {
    // Both unassign and DELETE return 404 → idempotent success.
    let mut server = mockito::Server::new();
    server
        .mock("POST", "/v1/floating_ips/999/actions/unassign")
        .with_status(404)
        .with_body(r#"{"error":{"code":"not_found","message":"x"}}"#)
        .create();
    server
        .mock("DELETE", "/v1/floating_ips/999")
        .with_status(404)
        .with_body(r#"{"error":{"code":"not_found","message":"x"}}"#)
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    client
        .delete_floating_ip(999)
        .expect("delete_floating_ip is idempotent");
}

#[test]
fn list_server_types_decodes_typed_payload() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/server_types")
        .match_query(mockito::Matcher::Any)
        .match_header("Authorization", "Bearer test-token")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{
              "server_types": [
                {
                  "id": 109,
                  "name": "cpx22",
                  "architecture": "x86",
                  "cpu_type": "shared",
                  "cores": 2,
                  "memory": 4,
                  "disk": 80,
                  "deprecation": null,
                  "locations": [
                    {"name": "nbg1", "available": true},
                    {"name": "fsn1", "available": true}
                  ]
                },
                {
                  "id": 104,
                  "name": "cx22",
                  "architecture": "x86",
                  "cpu_type": "shared",
                  "cores": 2,
                  "memory": 4,
                  "disk": 40,
                  "deprecation": {
                    "announced": "2025-10-01T00:00:00Z",
                    "unavailable_after": "2026-04-01T00:00:00Z"
                  },
                  "locations": [
                    {"name": "nbg1", "available": false}
                  ]
                }
              ]
            }"#,
        )
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let resp = client
        .list_server_types()
        .expect("list_server_types should succeed");
    assert_eq!(resp.server_types.len(), 2);
    let cpx22 = &resp.server_types[0];
    assert_eq!(cpx22.id, 109);
    assert_eq!(cpx22.name, "cpx22");
    assert_eq!(cpx22.architecture, "x86");
    assert_eq!(cpx22.cpu_type, "shared");
    assert_eq!(cpx22.cores, 2);
    assert_eq!(cpx22.memory, 4.0);
    assert_eq!(cpx22.disk, 80);
    assert!(cpx22.deprecation.is_none());
    assert_eq!(cpx22.locations.len(), 2);
    assert_eq!(cpx22.locations[0].name, "nbg1");
    assert!(cpx22.locations[0].available);
    let cx22 = &resp.server_types[1];
    assert!(cx22.deprecation.is_some());
    assert!(!cx22.locations[0].available);
    m.assert();
}

#[test]
fn list_server_types_maps_4xx_to_hetzner_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/server_types")
        .match_query(mockito::Matcher::Any)
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"code":"unauthorized","message":"bad token"}}"#)
        .create();

    let client = HetznerCloudClient::new(server.url(), "wrong");
    let err = client.list_server_types().unwrap_err();
    match err {
        CliError::Hetzner { status, code, .. } => {
            assert_eq!(status, 401);
            assert_eq!(code, "unauthorized");
        }
        other => panic!("expected Hetzner error, got {other:?}"),
    }
}

#[test]
fn list_server_types_follows_pagination() {
    let mut srv = mockito::Server::new();
    let base = r#"{"id":%ID%,"name":"%N%","architecture":"x86","cpu_type":"shared","cores":2,"memory":4.0,"disk":40,"deprecation":null,"locations":[],"prices":[]}"#;
    let p1_body = format!(
        r#"{{"server_types":[{}],"meta":{{"pagination":{{"page":1,"per_page":50,"next_page":2}}}}}}"#,
        base.replace("%ID%", "1").replace("%N%", "cx22")
    );
    let p2_body = format!(
        r#"{{"server_types":[{}],"meta":{{"pagination":{{"page":2,"per_page":50,"next_page":null}}}}}}"#,
        base.replace("%ID%", "2").replace("%N%", "cx32")
    );
    let p1 = srv
        .mock("GET", "/v1/server_types")
        .match_query(mockito::Matcher::UrlEncoded("page".into(), "1".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(p1_body)
        .create();
    let p2 = srv
        .mock("GET", "/v1/server_types")
        .match_query(mockito::Matcher::UrlEncoded("page".into(), "2".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(p2_body)
        .create();
    let client = HetznerCloudClient::new(srv.url(), "tok");
    let all = client.list_server_types().expect("should succeed");
    assert_eq!(all.server_types.len(), 2);
    assert_eq!(all.server_types[0].name, "cx22");
    assert_eq!(all.server_types[1].name, "cx32");
    p1.assert();
    p2.assert();
}

#[test]
fn list_server_types_guards_against_non_advancing_next_page() {
    // A misbehaving API pointing next_page back at the current page must not hang.
    let mut srv = mockito::Server::new();
    let body = r#"{"server_types":[{"id":1,"name":"cx22","architecture":"x86","cpu_type":"shared","cores":2,"memory":4.0,"disk":40,"deprecation":null,"locations":[],"prices":[]}],"meta":{"pagination":{"page":1,"per_page":50,"next_page":1}}}"#;
    let m = srv
        .mock("GET", "/v1/server_types")
        .match_query(mockito::Matcher::UrlEncoded("page".into(), "1".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create();
    let client = HetznerCloudClient::new(srv.url(), "tok");
    let all = client.list_server_types().expect("should succeed");
    assert_eq!(all.server_types.len(), 1); // fetched once, did not loop forever
    m.assert(); // exactly one request made
}

/// Standard Hetzner error envelope used in every Err::Status test.
fn hetzner_error_body(code: &str, message: &str) -> String {
    format!(r#"{{"error":{{"code":"{code}","message":"{message}"}}}}"#)
}

#[track_caller]
fn assert_hetzner(err: CliError, expected_status: u16, expected_code: &str) {
    match err {
        CliError::Hetzner { status, code, .. } => {
            assert_eq!(status, expected_status, "status code");
            assert_eq!(code, expected_code, "error code");
        }
        other => panic!("expected Hetzner error, got {other:?}"),
    }
}

#[test]
fn list_ssh_keys_maps_status_error_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/ssh_keys")
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("unauthorized", "bad token"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "wrong");
    assert_hetzner(client.list_ssh_keys().unwrap_err(), 401, "unauthorized");
}

#[test]
fn list_networks_maps_status_error_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/networks")
        .with_status(403)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("forbidden", "no access"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(client.list_networks().unwrap_err(), 403, "forbidden");
}

#[test]
fn list_firewalls_maps_status_error_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/firewalls")
        .with_status(500)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("internal_error", "boom"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(client.list_firewalls().unwrap_err(), 500, "internal_error");
}

#[test]
fn list_floating_ips_maps_status_error_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/floating_ips")
        .with_status(429)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("rate_limited", "slow down"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(client.list_floating_ips().unwrap_err(), 429, "rate_limited");
}

#[test]
fn create_server_maps_status_error_to_hetzner() {
    use cli_providers::hetzner_cloud::ServerCreateRequest;
    use std::collections::BTreeMap;

    let mut server = mockito::Server::new();
    server
        .mock("POST", "/v1/servers")
        .with_status(422)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("invalid_input", "image not found"))
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let req = ServerCreateRequest {
        name: "platform-1".into(),
        server_type: "cx22".into(),
        image: "ubuntu-bogus".into(),
        location: "nbg1".into(),
        labels: BTreeMap::new(),
        start_after_create: true,
        ssh_keys: None,
        networks: None,
        firewalls: None,
        user_data: None,
    };
    assert_hetzner(
        client.create_server(&req).unwrap_err(),
        422,
        "invalid_input",
    );
}

#[test]
fn create_ssh_key_maps_status_error_to_hetzner() {
    use cli_providers::hetzner_cloud::SshKeyCreateRequest;
    use std::collections::BTreeMap;

    let mut server = mockito::Server::new();
    server
        .mock("POST", "/v1/ssh_keys")
        .with_status(409)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("uniqueness_error", "name taken"))
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let req = SshKeyCreateRequest {
        name: "k1".into(),
        public_key: "ssh-ed25519 AAAA".into(),
        labels: BTreeMap::new(),
    };
    assert_hetzner(
        client.create_ssh_key(&req).unwrap_err(),
        409,
        "uniqueness_error",
    );
}

#[test]
fn create_network_maps_status_error_to_hetzner() {
    use cli_providers::hetzner_cloud::{NetworkCreateRequest, Subnet};
    use std::collections::BTreeMap;

    let mut server = mockito::Server::new();
    server
        .mock("POST", "/v1/networks")
        .with_status(422)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("invalid_input", "ip range overlap"))
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let req = NetworkCreateRequest {
        name: "net".into(),
        ip_range: "10.0.0.0/16".into(),
        subnets: vec![Subnet {
            kind: "cloud".into(),
            ip_range: "10.0.0.0/24".into(),
            network_zone: "eu-central".into(),
        }],
        labels: BTreeMap::new(),
    };
    assert_hetzner(
        client.create_network(&req).unwrap_err(),
        422,
        "invalid_input",
    );
}

#[test]
fn create_firewall_maps_status_error_to_hetzner() {
    use cli_providers::hetzner_cloud::FirewallCreateRequest;
    use std::collections::BTreeMap;

    let mut server = mockito::Server::new();
    server
        .mock("POST", "/v1/firewalls")
        .with_status(422)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("invalid_input", "bad rule"))
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let req = FirewallCreateRequest {
        name: "fw".into(),
        rules: vec![],
        labels: BTreeMap::new(),
    };
    assert_hetzner(
        client.create_firewall(&req).unwrap_err(),
        422,
        "invalid_input",
    );
}

#[test]
fn create_floating_ip_maps_status_error_to_hetzner() {
    use cli_providers::hetzner_cloud::FloatingIpCreateRequest;
    use std::collections::BTreeMap;

    let mut server = mockito::Server::new();
    server
        .mock("POST", "/v1/floating_ips")
        .with_status(403)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("forbidden", "quota exceeded"))
        .create();

    let client = HetznerCloudClient::new(server.url(), "test-token");
    let req = FloatingIpCreateRequest {
        kind: "ipv4".into(),
        home_location: "nbg1".into(),
        server: Some(42),
        name: Some("egress".into()),
        labels: BTreeMap::new(),
    };
    assert_hetzner(
        client.create_floating_ip(&req).unwrap_err(),
        403,
        "forbidden",
    );
}

#[test]
fn delete_server_maps_5xx_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/servers/42")
        .with_status(500)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("internal_error", "boom"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(client.delete_server(42).unwrap_err(), 500, "internal_error");
}

#[test]
fn delete_ssh_key_maps_5xx_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/ssh_keys/7")
        .with_status(503)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("service_unavailable", "down"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(
        client.delete_ssh_key(7).unwrap_err(),
        503,
        "service_unavailable",
    );
}

#[test]
fn delete_network_maps_5xx_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/networks/100")
        .with_status(409)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("locked", "in use"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(client.delete_network(100).unwrap_err(), 409, "locked");
}

#[test]
fn delete_firewall_maps_5xx_to_hetzner() {
    let mut server = mockito::Server::new();
    server
        .mock("DELETE", "/v1/firewalls/200")
        .with_status(409)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("locked", "attached"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(client.delete_firewall(200).unwrap_err(), 409, "locked");
}

#[test]
fn delete_floating_ip_maps_5xx_to_hetzner() {
    let mut server = mockito::Server::new();
    // Defensive unassign returns ok so we reach the DELETE step
    // where the 5xx surfaces.
    server
        .mock("POST", "/v1/floating_ips/300/actions/unassign")
        .with_status(422)
        .with_body(r#"{"error":{"code":"service_error","message":"Floating IP is not assigned"}}"#)
        .create();
    server
        .mock("DELETE", "/v1/floating_ips/300")
        .with_status(500)
        .with_header("content-type", "application/json")
        .with_body(hetzner_error_body("internal_error", "boom"))
        .create();
    let client = HetznerCloudClient::new(server.url(), "test-token");
    assert_hetzner(
        client.delete_floating_ip(300).unwrap_err(),
        500,
        "internal_error",
    );
}

const SERVER_42: &str = r#"{"id":42,"name":"prod-node","status":"running","labels":{},
  "public_net":{"ipv4":{"ip":"203.0.113.10"},"ipv6":{"ip":"2001:db8:1::/64"}}}"#;

#[test]
fn get_server_reads_one_server_by_id() {
    let mut server = mockito::Server::new();
    let m = server
        .mock("GET", "/v1/servers/42")
        .match_header("Authorization", "Bearer t")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(format!(r#"{{"server":{SERVER_42}}}"#))
        .create();
    let got = HetznerCloudClient::new(server.url(), "t")
        .get_server(42)
        .unwrap()
        .expect("found");
    assert_eq!(got.id, 42);
    assert_eq!(got.public_net.unwrap().ipv4.unwrap().ip, "203.0.113.10");
    m.assert();
}

#[test]
fn get_server_404_is_none() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/servers/42")
        .with_status(404)
        .with_body(r#"{"error":{"code":"not_found","message":"nope"}}"#)
        .create();
    assert!(HetznerCloudClient::new(server.url(), "t")
        .get_server(42)
        .unwrap()
        .is_none());
}

#[test]
fn get_server_401_names_the_by_id_endpoint() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/servers/42")
        .with_status(401)
        .with_body(r#"{"error":{"code":"unauthorized","message":"bad"}}"#)
        .create();
    match HetznerCloudClient::new(server.url(), "t")
        .get_server(42)
        .unwrap_err()
    {
        CliError::Hetzner {
            status: 401,
            endpoint,
            ..
        } => assert!(endpoint.ends_with("/v1/servers/42"), "{endpoint}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_client_debug_never_shows_the_token() {
    let c = HetznerCloudClient::new("http://x", "hunter2hunter2");
    assert!(!format!("{c:?}").contains("hunter2"));
}

#[test]
fn a_caller_built_agent_bounds_every_read() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); // accepts, never answers
    let url = format!("http://{}", silent.local_addr().unwrap());
    let agent = ureq::AgentBuilder::new()
        .timeout_read(std::time::Duration::from_millis(200))
        .build();
    let client = HetznerCloudClient::with_agent(url, "t", agent);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send((
            client.list_locations().is_err(),
            client.get_server(1).is_err(),
        ));
    });
    let (a, b) = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("both requests give up at the agent's read timeout");
    assert!(a && b);
    drop(silent);
}

#[test]
fn a_server_type_page_reports_only_a_next_page_that_advances() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v1/server_types")
        .match_query(mockito::Matcher::UrlEncoded("page".into(), "2".into()))
        .with_status(200)
        .with_body(r#"{"server_types":[],"meta":{"pagination":{"next_page":2}}}"#)
        .create();
    let (types, next) = HetznerCloudClient::new(server.url(), "t")
        .list_server_types_page(2)
        .unwrap();
    assert!(types.is_empty());
    assert_eq!(next, None, "a page that does not advance ends the listing");
}

/// What a request that got no answer must come back as (WI-453): `ProviderApiUnreachable`,
/// its cause naming the URL once — ureq's own text starts with the URL too.
fn assert_unreachable(err: CliError, url: &str, account: &str) {
    match err {
        CliError::ProviderApiUnreachable { provider, cause } => {
            assert_eq!(provider, "hetzner-cloud");
            let text = cause.to_string();
            assert!(
                text.starts_with(&format!("transport error talking to {url}: {account}")),
                "{text}"
            );
            assert_eq!(text.matches(url).count(), 1, "the URL twice: {text}");
        }
        other => panic!("expected ProviderApiUnreachable, got {other:?}"),
    }
}

/// WI-453: a refused connection got `apprafter::cli::other` from every request, which each
/// caller then classified its own way (the catalogue `request_failed`, the ping
/// `provider_unreachable`). The client classifies it once, the same for every request.
#[test]
fn a_refused_connection_is_provider_unreachable_on_every_request() {
    let base = "http://127.0.0.1:1";
    let client = HetznerCloudClient::new(base, "t");
    let refused = "Connection Failed: Connect error: ";
    assert_unreachable(
        client.list_locations().map(|_| ()).unwrap_err(),
        &format!("{base}/v1/locations"),
        refused,
    );
    assert_unreachable(
        client.list_server_types_page(1).map(|_| ()).unwrap_err(),
        &format!("{base}/v1/server_types"),
        refused,
    );
    assert_unreachable(
        client.get_server(7).map(|_| ()).unwrap_err(),
        &format!("{base}/v1/servers/7"),
        refused,
    );
    assert_unreachable(
        client.list_servers().map(|_| ()).unwrap_err(),
        &format!("{base}/v1/servers"),
        refused,
    );
    // The DELETE retry loop has its own match: the same classification.
    assert_unreachable(
        client.delete_firewall(3).unwrap_err(),
        &format!("{base}/v1/firewalls/3"),
        refused,
    );
}

/// A name that does not resolve is no answer too.
#[test]
fn a_failed_lookup_is_provider_unreachable() {
    let agent = ureq::AgentBuilder::new()
        .resolver(|_: &str| -> std::io::Result<Vec<std::net::SocketAddr>> {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such host",
            ))
        })
        .build();
    let client = HetznerCloudClient::with_agent("http://api.example.test", "t", agent);
    assert_unreachable(
        client.list_locations().map(|_| ()).unwrap_err(),
        "http://api.example.test/v1/locations",
        "Dns Failed: ",
    );
}

/// A request the API never answers within the agent's bound is no answer too.
#[test]
fn a_timeout_is_provider_unreachable() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); // accepts, never answers
    let url = format!("http://{}", silent.local_addr().unwrap());
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_millis(200))
        .build();
    let client = HetznerCloudClient::with_agent(url.clone(), "t", agent);
    assert_unreachable(
        client.list_locations().map(|_| ()).unwrap_err(),
        &format!("{url}/v1/locations"),
        "Network Error: ",
    );
    drop(silent);
}

/// What ureq refuses before it sends anything (here a scheme it does not speak) is not "the API
/// did not answer": it stays the catch-all, and names the URL once as well.
#[test]
fn a_request_ureq_refuses_to_send_is_not_unreachable() {
    let client = HetznerCloudClient::new("ftp://127.0.0.1:1", "t");
    match client.list_locations().map(|_| ()).unwrap_err() {
        CliError::Other(text) => {
            let url = "ftp://127.0.0.1:1/v1/locations";
            assert!(
                text.starts_with(&format!("transport error talking to {url}: Unknown Scheme")),
                "{text}"
            );
            assert_eq!(text.matches(url).count(), 1, "the URL twice: {text}");
        }
        other => panic!("expected the catch-all, got {other:?}"),
    }
}
