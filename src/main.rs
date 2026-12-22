// SPDX-License-Identifier: Apache-2.0
//! The dataset discovery service of the Health-RI catalogue: reads the settings and serves the API.

use healthri_discovery_service::{app, config::Config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `healthri-discovery-service healthcheck`: for the HEALTHCHECK of the image, which has no shell and no curl
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        std::process::exit(healthcheck());
    }

    let tracer = healthri_discovery_service::observability::init_tracing();

    let config = Config::from_env();
    let port = config.port;
    let settings = healthri_discovery_service::observability::Observability::from_env();
    let ckan = healthri_discovery_service::observability::ErrorLog::of(&config.ckan_url).0;
    let cors_origins = config.cors_origins.len();
    let app = app(config)?;

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(
        event = "startup",
        port,
        version = env!("CARGO_PKG_VERSION"),
        ckan,
        cors_origins,
        trusted_proxies = settings.trusted_proxies,
        client_ip = ?settings.ip_mode,
        otlp = settings.otel,
    );
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(shutdown())
        .await?;
    if let Some(tracer) = tracer {
        let _ = tracer.shutdown();
    }
    Ok(())
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}

/// Asks the running service on this machine whether it is up: 0 when `/health` answers 200, else 1.
fn healthcheck() -> i32 {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let port = Config::from_env().port;
    let answer = TcpStream::connect(("127.0.0.1", port)).and_then(|mut stream| {
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head)?;
        Ok(head)
    });
    match answer {
        Ok(head) if &head[9..12] == b"200" => 0,
        _ => 1,
    }
}
