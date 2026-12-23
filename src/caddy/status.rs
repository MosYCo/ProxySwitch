use super::generator::generate_project_route;
use crate::model::{Config, Project, RouteStatus};
use serde_json::Value;
use RouteStatus::{Matched, Unknown, Unmatched};

// Interpret the native routes BackSwitch generates, not arbitrary Caddy modules.
// In particular a project name in log_append is not evidence of forwarding.
pub fn route_status(config: &Config, project: &Project, runtime: Option<&Value>) -> RouteStatus {
    if !project.has_proxy_route() {
        return Unmatched;
    }
    let Some(runtime) = runtime.filter(|value| value.is_object()) else {
        return Unknown;
    };
    let Some(servers) = runtime.pointer("/apps/http/servers") else {
        return Unmatched;
    };
    let Some(servers) = servers.as_object() else {
        return Unknown;
    };
    let mut listener = None;
    for server in servers.values() {
        let Some(addresses) = server["listen"].as_array() else {
            return Unknown;
        };
        if addresses.iter().any(|addr| addr == &project.listen)
            && listener.replace(server).is_some()
        {
            return Unknown;
        }
    }
    let Some(server) = listener else {
        return Unmatched;
    };
    let Some(routes) = server["routes"].as_array() else {
        return if server.get("routes").is_none() {
            Unmatched
        } else {
            Unknown
        };
    };
    let expected = generate_project_route(project, config).unwrap();
    let entry = project.route_path().unwrap_or_else(|| "/".into());
    let nested_prefix = if entry == "/" {
        "/".to_string()
    } else {
        format!("{entry}/")
    };
    // Only a more specific nested project may legitimately precede this entry.
    // A broader route placed before it would actually shadow the project.
    let nested: Vec<Value> = config
        .projects
        .values()
        .filter(|other| {
            other.name != project.name
                && other.listen == project.listen
                && other.has_proxy_route()
                && other
                    .route_path()
                    .is_some_and(|path| path.starts_with(&nested_prefix))
        })
        .filter_map(|other| generate_project_route(other, config))
        .collect();
    for route in routes {
        if !route.is_object() {
            return Unknown;
        }
        if route["match"] == expected["match"] {
            return compare_handlers(route, &expected);
        }
        if nested.iter().any(|other| {
            route["match"] == other["match"] && compare_handlers(route, other) == Matched
        }) {
            continue;
        }
        // An unrelated route that could catch the entry or any of its subpaths
        // makes complete forwarding impossible to confirm.
        if route.get("match").is_none() {
            return Unknown;
        }
        let Some(sets) = route["match"].as_array() else {
            return Unknown;
        };
        if sets.is_empty() {
            return Unknown;
        }
        for set in sets {
            let Some(paths) = set["path"].as_array() else {
                return Unknown;
            };
            if set
                .as_object()
                .is_some_and(|object| object.keys().any(|key| key != "path"))
            {
                return Unknown;
            }
            for pattern in paths {
                let Some(pattern) = pattern.as_str() else {
                    return Unknown;
                };
                if pattern.contains(['{', '}'])
                    || pattern.matches('*').count() > 1
                    || (pattern.contains('*') && !pattern.ends_with('*'))
                    || catches(pattern, &entry)
                {
                    return Unknown;
                }
            }
        }
    }
    Unmatched
}

fn catches(pattern: &str, entry: &str) -> bool {
    // A bare star intercepts every path, including the root entry.
    if pattern == "*" || pattern == "/*" {
        return true;
    }
    // Caddy matches paths case-insensitively. Go path.Match also supports ?,
    // character classes and escapes; percent-encoded patterns use escaped-path
    // matching, and non-ASCII case folding differs from ASCII. Rather than
    // reimplement these, treat any such pattern as potentially intersecting.
    let pattern = pattern.to_ascii_lowercase();
    let entry = entry.to_ascii_lowercase();
    if pattern.contains(['?', '[', ']', '\\', '{', '}', '%'])
        || pattern.contains("//")
        || entry.contains("//")
        || !pattern.is_ascii()
        || !entry.is_ascii()
    {
        return true;
    }
    if entry == "/" {
        return pattern.starts_with('/');
    }
    let subtree = format!("{entry}/");
    if let Some(prefix) = pattern.strip_suffix('*') {
        if prefix.is_empty() || prefix.contains('*') {
            return true;
        }
        // Compare whole path segments: /api-v2/* and /api2/* are siblings of
        // /api, not subpaths, while /api/* still captures all of its children.
        entry.starts_with(prefix) || prefix.starts_with(&subtree)
    } else {
        // An exact ancestor pattern does not match its descendants.
        pattern == entry || pattern.starts_with(&subtree)
    }
}

fn compare_handlers(route: &Value, expected: &Value) -> RouteStatus {
    let Some(handlers) = route["handle"].as_array() else {
        return Unknown;
    };
    let mut wanted = expected["handle"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["handler"] != "log_append");
    for handler in handlers {
        match handler["handler"].as_str() {
            Some("log_append") => continue,
            Some("rewrite") => {
                if Some(handler) != wanted.next() {
                    return Unmatched;
                }
            }
            Some("reverse_proxy") => {
                let Some(proxy) = wanted.next() else {
                    return Unmatched;
                };
                let transport = &handler["transport"];
                if proxy["handler"] != "reverse_proxy"
                    || handler["upstreams"] != proxy["upstreams"]
                    || !handler["rewrite"].is_null()
                    || !handler["dynamic_upstreams"].is_null()
                    || (!transport.is_null() && transport["protocol"] != "http")
                    || transport["tls"].is_object() != proxy["transport"]["tls"].is_object()
                {
                    return Unmatched;
                }
            }
            Some("static_response" | "file_server") => return Unmatched,
            _ => return Unknown,
        }
    }
    if wanted.next().is_none() {
        Matched
    } else {
        Unmatched
    }
}
