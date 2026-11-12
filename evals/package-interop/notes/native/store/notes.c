#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include "sqlite3.h"

static int open_notes(const char *path, sqlite3 **db) {
    int rc = sqlite3_open(path, db);
    if (rc == SQLITE_OK) {
        rc = sqlite3_exec(*db, "create table if not exists notes(key text primary key, body blob not null)", 0, 0, 0);
    }
    return rc;
}

int wzk_put(const char *path, const char *key, const uint8_t *body, size_t len) {
    sqlite3 *db = 0;
    sqlite3_stmt *statement = 0;
    int rc = open_notes(path, &db);
    if (rc == SQLITE_OK) rc = sqlite3_prepare_v2(db, "insert or ignore into notes(key, body) values (?1, ?2)", -1, &statement, 0);
    if (rc == SQLITE_OK) rc = sqlite3_bind_text(statement, 1, key, -1, SQLITE_STATIC);
    if (rc == SQLITE_OK) rc = sqlite3_bind_blob64(statement, 2, body, len, SQLITE_STATIC);
    if (rc == SQLITE_OK) {
        rc = sqlite3_step(statement);
        if (rc == SQLITE_DONE) rc = SQLITE_OK;
    }
    sqlite3_finalize(statement);
    sqlite3_close(db);
    return rc;
}

long long wzk_get(const char *path, const char *key, uint8_t *dst, size_t cap) {
    sqlite3 *db = 0;
    sqlite3_stmt *statement = 0;
    long long result;
    int rc = open_notes(path, &db);
    if (rc == SQLITE_OK) rc = sqlite3_prepare_v2(db, "select body from notes where key = ?1", -1, &statement, 0);
    if (rc == SQLITE_OK) rc = sqlite3_bind_text(statement, 1, key, -1, SQLITE_STATIC);
    if (rc != SQLITE_OK) {
        result = -rc;
    } else if ((rc = sqlite3_step(statement)) == SQLITE_DONE) {
        result = -SQLITE_NOTFOUND;
    } else if (rc != SQLITE_ROW) {
        result = -rc;
    } else if ((size_t)sqlite3_column_bytes(statement, 0) > cap) {
        result = -SQLITE_TOOBIG;
    } else {
        result = sqlite3_column_bytes(statement, 0);
        if (result > 0) memcpy(dst, sqlite3_column_blob(statement, 0), (size_t)result);
    }
    sqlite3_finalize(statement);
    sqlite3_close(db);
    return result;
}
