#include "sqlite3.h"

typedef long long (*row_fn)(void *ctx, long long value);

void *wzk_open(const char *path) {
    sqlite3 *db = 0;
    if (sqlite3_open(path, &db) != SQLITE_OK) {
        sqlite3_close(db);
        return 0;
    }
    return db;
}

int wzk_exec(void *db, const char *sql) {
    return sqlite3_exec((sqlite3 *)db, sql, 0, 0, 0);
}

int wzk_query_int(void *db, const char *sql, row_fn on_row, void *ctx) {
    sqlite3_stmt *statement = 0;
    int rc = sqlite3_prepare_v2((sqlite3 *)db, sql, -1, &statement, 0);
    if (rc != SQLITE_OK) {
        return rc;
    }
    while ((rc = sqlite3_step(statement)) == SQLITE_ROW) {
        if (on_row(ctx, sqlite3_column_int64(statement, 0)) != 0) {
            sqlite3_finalize(statement);
            return SQLITE_ABORT;
        }
    }
    sqlite3_finalize(statement);
    return rc == SQLITE_DONE ? 0 : rc;
}
