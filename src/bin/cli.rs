use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    
    if args.len() < 2 {
        print_help();
        return Ok(());
    }
    
    match args[1].as_str() {
        "status" => cmd_status().await?,
        "nodes" => cmd_nodes().await?,
        "relocate" => cmd_relocate(&args[2..]).await?,
        "metrics" => cmd_metrics().await?,
        "health" => cmd_health().await?,
        _ => print_help(),
    }
    
    Ok(())
}

async fn cmd_status() -> Result<()> {
    let client: reqwest::Client = reqwest::Client::new();
    let resp: reqwest::Response = client.get("http://localhost:8080/status")
        .send()
        .await?;
    
    let data: serde_json::Value = resp.json().await?;
    println!("{}", serde_json::to_string_pretty(&data)?);
    Ok(())
}

async fn cmd_nodes() -> Result<()> {
    let client: reqwest::Client = reqwest::Client::new();
    let resp: reqwest::Response = client.get("http://localhost:8080/nodes")
        .send()
        .await?;
    
    let data: serde_json::Value = resp.json().await?;
    println!("{}", serde_json::to_string_pretty(&data)?);
    Ok(())
}

async fn cmd_relocate(args: &[String]) -> Result<()> {
    if args.is_empty() {
        println!("Usage: hydra-cli relocate <node_id>");
        return Ok(());
    }
    
    let node_id: &String = &args[0];
    let client: reqwest::Client = reqwest::Client::new();
    let resp: reqwest::Response = client.post(&format!("http://localhost:8080/nodes/{}/relocate", node_id))
        .send()
        .await?;
    
    let data: serde_json::Value = resp.json().await?;
    println!("{}", serde_json::to_string_pretty(&data)?);
    Ok(())
}

async fn cmd_metrics() -> Result<()> {
    let client: reqwest::Client = reqwest::Client::new();
    let resp: reqwest::Response = client.get("http://localhost:8080/metrics")
        .send()
        .await?;
    
    let text: String = resp.text().await?;
    println!("{}", text);
    Ok(())
}

async fn cmd_health() -> Result<()> {
    let client: reqwest::Client = reqwest::Client::new();
    let resp: reqwest::Response = client.get("http://localhost:8080/health")
        .send()
        .await?;
    
    if resp.status().is_success() {
        println!("✅ HydraVPN is healthy");
    } else {
        println!("❌ HydraVPN is unhealthy");
    }
    Ok(())
}

fn print_help() {
    println!(r#"
HydraVPN CLI v1.0

Usage:
    hydra-cli status     - Show system status
    hydra-cli nodes      - List all nodes
    hydra-cli relocate <id> - Relocate a node
    hydra-cli metrics    - Show metrics
    hydra-cli health     - Check health
"#);
}