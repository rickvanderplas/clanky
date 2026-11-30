# Running clanky-server

`clanky-server` is the hub that keeps every device in sync ([ADR 0004](adr/0004-sync-across-devices.md)). It runs on an always-on machine, for example a small VM or LXC container, and devices pair with it from **Settings → Sync**.

This guide runs it behind a [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/), so devices reach it over HTTPS from anywhere while no port is open on your network.

```
 device ──HTTPS──▶ Cloudflare ──tunnel──▶ cloudflared ──HTTP, local──▶ clanky-server :7457
```

## Security model

Knowing the address is not enough to use the server.

- **Device tokens.** Every request except pairing needs a device token: 256 random bits, given to a device once when it pairs. The server stores only a SHA-256 hash. A lost device is revoked from Settings → Sync on any other device.
- **Pairing codes.** A device pairs with a one-time code that you create on the server or from an already paired device. A code works once and expires after 10 minutes.
- **Rate limits.** After 20 wrong pairing codes in 10 minutes the server refuses all pairing until the window passes. After 30 unknown tokens in a minute from one address, that address is refused for the rest of the minute. Behind Cloudflare the address comes from `CF-Connecting-IP`.
- **TLS.** Cloudflare terminates HTTPS; the hop from `cloudflared` to the server stays on the machine (or the compose network). The app refuses plain `http://` except on this computer, a private network or Tailscale.
- **No open ports.** The server listens on `127.0.0.1` (systemd) or only on the compose network (Docker). `cloudflared` makes an outgoing connection.

The hub holds everyone's memory, so treat the machine as sensitive: keep it updated, back up its data folder, and don't give other services on it access to that folder.

### Cloudflare Access

Access with a browser login does not work for the app: the app talks to the API directly and can't complete a login page. The device tokens above take that role. If you want an extra layer, add a WAF custom rule in Cloudflare, for example *block when country is not NL*, or limit the hostname to the paths the app uses (`/pair`, `/status`, `/sync/`, `/devices`, `/pairing-codes`).

## 1. Create the tunnel

In the Cloudflare dashboard:

1. **Zero Trust → Networks → Tunnels → Create a tunnel**, type *Cloudflared*. Give it a name such as `clanky`.
2. Copy the tunnel token from the install command it shows (the long string after `--token`). Don't commit it anywhere.
3. Under **Public hostnames**, add a hostname, for example `clanky.example.com`, with service:
   - Docker: `http://clanky-server:7457`
   - systemd: `http://localhost:7457`

The default tunnel settings are fine. A pull waits up to 25 seconds for news and a push is at most 64 MB, both within Cloudflare's limits.

## 2. Run the server

Pick one. Both work in a Debian or Ubuntu VM or LXC container.

### Option A: Docker Compose

Needs Docker with the compose plugin. In a Proxmox LXC container, turn on *nesting* in the container's options first.

```sh
git clone https://github.com/rickvanderplas/clanky.git
cd clanky/deploy
cp .env.example .env          # paste the tunnel token after TUNNEL_TOKEN=
docker compose up -d --build
docker compose logs -f        # "listening on http://0.0.0.0:7457" and "Registered tunnel connection"
```

Data lives in the `clanky-data` volume. The server publishes no ports; only `cloudflared` reaches it.

### Option B: binary and systemd

Build on the machine (needs Rust from [rustup.rs](https://rustup.rs)) or copy a binary built elsewhere for the same architecture:

```sh
cargo build --release --locked -p clanky-server
sudo install target/release/clanky-server /usr/local/bin/
sudo useradd --system --no-create-home --shell /usr/sbin/nologin clanky
sudo cp deploy/clanky-server.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now clanky-server
```

Then install `cloudflared` from [Cloudflare's package repository](https://pkg.cloudflare.com/) and run it as a service with your token:

```sh
sudo cloudflared service install <tunnel token>
```

## 3. Pair your devices

Create a pairing code on the server:

```sh
# Docker
docker compose exec clanky-server clanky-server --data /data pair
# systemd
sudo -u clanky clanky-server --data /var/lib/clanky-server pair
```

On the device, open **Settings → Sync** and enter `https://clanky.example.com` and the code. The first device to pair with an empty server uploads its data as the starting state. Pair the next devices from Settings → Sync on a paired device, or with a new code from the server.

A code from the server's command line pairs the device as the owner. Only the owner can create pairing codes from the app.

## Backups

Everything is in the data folder: `clanky.db` (the hub's copy of all synced data) and `devices.db` (paired devices and pending codes). Stop the server or use `sqlite3 clanky.db ".backup backup.db"` for a consistent copy.

- Docker: the `clanky-data` volume, usually under `/var/lib/docker/volumes/`.
- systemd: `/var/lib/clanky-server`.

A Proxmox backup of the whole VM or container also works.

## Updating

```sh
git pull
# Docker
docker compose up -d --build
# systemd
cargo build --release --locked -p clanky-server
sudo install target/release/clanky-server /usr/local/bin/ && sudo systemctl restart clanky-server
```

## Command line

```
clanky-server [--data DIR] [--listen ADDR] [--name NAME]
clanky-server pair [--data DIR]
```

- `--data`: folder for the databases, default `clanky-data`.
- `--listen`: address to listen on, default `127.0.0.1:7457`.
- `--name`: the name devices show for this server, default `Clanky server`.
