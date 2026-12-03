use std::{env, error::Error, io};

use tokio::net::TcpListener;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt().with_target(false).init();

    let bind = match env::var("RELAY_BIND") {
        Ok(bind) => bind,
        Err(env::VarError::NotPresent) => "0.0.0.0:8787".to_owned(),
        Err(error) => return Err(error.into()),
    };
    let access_token = match env::var("RELAY_ACCESS_TOKEN") {
        Ok(token) if token.is_empty() => {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "RELAY_ACCESS_TOKEN is empty").into(),
            );
        }
        Ok(token) => Some(token),
        Err(env::VarError::NotPresent) => None,
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "RELAY_ACCESS_TOKEN is not UTF-8",
            )
            .into());
        }
    };

    let listener = TcpListener::bind(&bind).await?;
    tracing::info!(address = %listener.local_addr()?, "tether-relay listening");
    axum::serve(listener, tether_relay::router(access_token)).await?;
    Ok(())
}
