# Uninstallation

> **Warning:** Deleting persistent volumes or `/opt/openoxide/storage` permanently removes the SQLite database, encrypted secrets, file logs, and the panel's `agent-ca/` certificate authority. Back up anything you need first.

## Docker Compose Mode

```sh
cd ~/openoxide   # or your OPENOXIDE_DIR
docker compose down          # keeps openoxide_storage volume
# To delete all data permanently:
docker compose down -v
```

## Docker Swarm Mode

```sh
docker stack rm openoxide-panel
# Optionally remove overlay networks and volume once stopped:
# docker volume rm openoxide-storage
```

## Binary + systemd Mode

```sh
sudo systemctl stop openoxide
sudo systemctl disable openoxide
sudo rm -f /etc/systemd/system/openoxide.service
sudo systemctl daemon-reload
# Review before deleting data:
# sudo rm -rf /opt/openoxide
```

## Removing `openoxide-host` from a Managed Server

```sh
sudo systemctl stop openoxide-host
sudo systemctl disable openoxide-host
sudo rm -f /etc/systemd/system/openoxide-host.service
sudo systemctl daemon-reload
# Remove certs/binary only after confirming the server is detached in the panel:
# sudo rm -rf /etc/openoxide /usr/local/bin/openoxide-host
```
