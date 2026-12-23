use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("email").unique();
            table.string("password");
        })
        .await?;
    tx.schema()
        .create("tokens", |table| {
            table.string("token").primary();
            table.big_integer("user_id");
        })
        .await?;
    tx.schema()
        .create("posts", |table| {
            table.id();
            table.big_integer("user_id");
            table.string("title");
        })
        .await
}
