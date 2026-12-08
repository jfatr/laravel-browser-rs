use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE users (id INTEGER PRIMARY KEY, email VARCHAR(255) NOT NULL UNIQUE, password VARCHAR(255) NOT NULL)")
        .statement()
        .await?;
    tx.query("CREATE TABLE tokens (token VARCHAR(80) PRIMARY KEY, user_id INTEGER NOT NULL)")
        .statement()
        .await?;
    tx.query("CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, title VARCHAR(255) NOT NULL)")
        .statement()
        .await?;
    Ok(())
}
