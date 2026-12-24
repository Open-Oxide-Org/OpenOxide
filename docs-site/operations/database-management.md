# Database Management

OpenOxide deploys and manages **6 database service types** as containerized services:

- **PostgreSQL**
- **MySQL**
- **MariaDB**
- **MongoDB**
- **Redis**
- **libSQL**

## Creating & Configuring Databases

1. Inside a project environment, create a new **Database** service.
2. OpenOxide stores database passwords encrypted (`db_password_encrypted: Encrypted<String>`).
3. Attach persistent volumes under **Mounts** so data survives restarts and redeployments.
4. Configure memory reservations and custom Docker networks in service settings.
5. Schedule automated backups to an S3-compatible destination (see [Backups & Restoration](/operations/backups-and-restore)).

## Panel Database vs Managed Databases

- Managed **application databases** run as Docker/Swarm services on your servers.
- The **OpenOxide control panel itself** currently compiles SQLite only (`features = ["database-sqlite", "s3", "reverb"]`), stored at `storage/database.sqlite` inside the persistent storage volume. Migrations remain written portably for SQLite and PostgreSQL.

## Dev-Only SQLite Studio

In debug builds (`#[cfg(debug_assertions)]`), OpenOxide exposes a read/query inspector at `/dev/db`. It is **not** compiled into release binaries.
