//! The crypto store finds pending key backups and secret requests without
//! reading the completed ones, and an earlier Koushi can still open it (#2724).

use std::path::Path;

use koushi_sdk::{
    MatrixClientStoreConfig, MatrixClientStoreKey, SavedCryptoStorePreflight,
    preflight_saved_crypto_store,
};
use matrix_sdk::{
    SqliteCryptoStore,
    ruma::{device_id, user_id},
};
use matrix_sdk_base::crypto::{OlmMachineBuilder, store::CryptoStore};
use rusqlite::{Connection, StatementStatus};

const KEY: [u8; 32] = [7; 32];
const USER: &str = "@member:example.invalid";
const DEVICE: &str = "MEMBERDEVICE";
const INDEXES: [&str; 2] = [
    "inbound_group_session_not_backed_up_idx",
    "key_requests_unsent_idx",
];

/// The two queries which the SDK repeats in the background.
const PENDING_QUERIES: [&str; 2] = [
    "SELECT data FROM inbound_group_session WHERE backed_up = FALSE LIMIT 100",
    "SELECT data FROM key_requests WHERE sent_out = FALSE",
];

fn database(store: &Path) -> Connection {
    Connection::open(store.join("matrix-sdk-crypto.sqlite3")).expect("crypto database")
}

fn schema_version(database: &Connection) -> Vec<u8> {
    database
        .query_row("SELECT value FROM kv WHERE key = 'version'", (), |row| {
            row.get(0)
        })
        .expect("schema version")
}

fn full_scan_steps(database: &Connection) -> [i32; 2] {
    PENDING_QUERIES.map(|query| {
        let mut statement = database.prepare(query).expect("query");
        let rows = statement
            .query_map((), |row| row.get::<_, Vec<u8>>(0))
            .expect("rows")
            .count();
        assert_eq!(rows, 0);
        statement.get_status(StatementStatus::FullscanStep)
    })
}

/// A saved account as Koushi 0.42.6 leaves it: the same schema version, without
/// the indexes, and with a history of completed work.
async fn store_of_an_earlier_version(path: &Path) {
    let store = SqliteCryptoStore::open_with_key(path, Some(&KEY))
        .await
        .expect("new store");
    OlmMachineBuilder::new(
        user_id!("@member:example.invalid"),
        device_id!("MEMBERDEVICE"),
    )
    .with_crypto_store(store.clone())
    .build()
    .await
    .expect("account");
    CryptoStore::close(&store).await.expect("close");

    let database = database(path);
    for index in INDEXES {
        database
            .execute_batch(&format!("DROP INDEX IF EXISTS {index}"))
            .expect("drop index");
    }
    database
        .execute_batch(
            "WITH RECURSIVE i(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM i WHERE x < 1000)
             INSERT INTO inbound_group_session (session_id, room_id, backed_up, data)
             SELECT randomblob(32), zeroblob(32), TRUE, zeroblob(64) FROM i;
             WITH RECURSIVE i(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM i WHERE x < 1000)
             INSERT INTO key_requests (request_id, sent_out, data, info)
             SELECT randomblob(32), TRUE, zeroblob(64), randomblob(32) FROM i;",
        )
        .expect("completed work");
}

#[tokio::test]
async fn saved_store_finds_pending_key_work_without_scanning_and_keeps_its_version() {
    let root = tempfile::tempdir().expect("store directory");
    let path = root.path().join("store");
    store_of_an_earlier_version(&path).await;
    let version = {
        let database = database(&path);
        assert!(full_scan_steps(&database).iter().all(|steps| *steps > 0));
        schema_version(&database)
    };

    let config = MatrixClientStoreConfig::new(&path, MatrixClientStoreKey::new(KEY));
    for _ in 0..2 {
        assert_eq!(
            preflight_saved_crypto_store(&config, Some(USER), Some(DEVICE)).await,
            SavedCryptoStorePreflight::PresentMatching
        );

        let database = database(&path);
        assert_eq!(full_scan_steps(&database), [0, 0]);
        // The way back: the earlier version finds the schema version it wrote.
        assert_eq!(schema_version(&database), version);
    }
}
