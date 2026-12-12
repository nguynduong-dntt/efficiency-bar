//! Just enough SQLite to read one database: the copy built into Windows
//! (`winsqlite3.dll`, present since Windows 10 version 1607), so the app
//! ships no database engine of its own.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

#[repr(C)]
struct Sqlite3 {
    _opaque: [u8; 0],
}
#[repr(C)]
struct Stmt {
    _opaque: [u8; 0],
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READONLY: c_int = 0x1;
const SQLITE_OPEN_URI: c_int = 0x40;
#[cfg(test)]
const SQLITE_OPEN_READWRITE: c_int = 0x2;
#[cfg(test)]
const SQLITE_OPEN_CREATE: c_int = 0x4;

#[link(name = "winsqlite3")]
unsafe extern "system" {
    fn sqlite3_open_v2(filename: *const c_char, db: *mut *mut Sqlite3, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close(db: *mut Sqlite3) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Sqlite3, ms: c_int) -> c_int;
    fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        sql: *const c_char,
        bytes: c_int,
        stmt: *mut *mut Stmt,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut Stmt, index: c_int, value: i64) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut Stmt,
        index: c_int,
        text: *const c_char,
        bytes: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut Stmt) -> c_int;
    fn sqlite3_column_int64(stmt: *mut Stmt, column: c_int) -> i64;
    fn sqlite3_column_blob(stmt: *mut Stmt, column: c_int) -> *const c_void;
    fn sqlite3_column_bytes(stmt: *mut Stmt, column: c_int) -> c_int;
    fn sqlite3_finalize(stmt: *mut Stmt) -> c_int;
}

/// An open database connection.
pub struct Db(*mut Sqlite3);

/// The current row of a query.
pub struct Row(*mut Stmt);

impl Db {
    /// Open an existing database without ever writing to it.
    pub fn open_read_only(path: &Path) -> Result<Db, String> {
        Self::open(path.to_str().ok_or("database path isn't valid Unicode")?, SQLITE_OPEN_READONLY)
    }

    /// Open a database another program keeps locked (a browser's history
    /// or favicons), read-only and without taking any lock. A read can see
    /// a half-written change and fail; callers treat that as "not found".
    pub fn open_unlocked(path: &Path) -> Result<Db, String> {
        let path = path.to_str().ok_or("database path isn't valid Unicode")?;
        let mut uri = String::from("file:///");
        for c in path.chars() {
            match c {
                '\\' => uri.push('/'),
                ' ' => uri.push_str("%20"),
                '%' => uri.push_str("%25"),
                '#' => uri.push_str("%23"),
                '?' => uri.push_str("%3F"),
                c => uri.push(c),
            }
        }
        uri.push_str("?immutable=1");
        Self::open(&uri, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI)
    }

    fn open(path: &str, flags: c_int) -> Result<Db, String> {
        let name = CString::new(path).map_err(|e| e.to_string())?;
        let mut db = std::ptr::null_mut();
        let rc = unsafe { sqlite3_open_v2(name.as_ptr(), &mut db, flags, std::ptr::null()) };
        // Even a failed open hands back a handle (for the message), which
        // `Db`'s drop then closes.
        let db = Db(db);
        if rc != SQLITE_OK {
            return Err(db.error());
        }
        // Windows writes to this database while we read it: wait out its
        // brief locks instead of failing.
        unsafe { sqlite3_busy_timeout(db.0, 500) };
        Ok(db)
    }

    fn error(&self) -> String {
        if self.0.is_null() {
            return "out of memory".into();
        }
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) }.to_string_lossy().into_owned()
    }

    /// Run `sql`, with `?1` bound to `param` if given, calling `each` for
    /// every row.
    pub fn query(&self, sql: &str, param: Option<i64>, each: impl FnMut(&Row)) -> Result<(), String> {
        self.run(sql, |stmt| if let Some(value) = param {
            unsafe { sqlite3_bind_int64(stmt, 1, value) };
        }, each)
    }

    /// Run `sql` with `?1` bound to the text `param`.
    pub fn query_text(&self, sql: &str, param: &str, each: impl FnMut(&Row)) -> Result<(), String> {
        // SQLITE_TRANSIENT: SQLite copies the text before this returns.
        const TRANSIENT: isize = -1;
        self.run(sql, |stmt| unsafe {
            sqlite3_bind_text(stmt, 1, param.as_ptr() as *const c_char, param.len() as c_int, TRANSIENT);
        }, each)
    }

    fn run(&self, sql: &str, bind: impl FnOnce(*mut Stmt), mut each: impl FnMut(&Row)) -> Result<(), String> {
        let sql = CString::new(sql).map_err(|e| e.to_string())?;
        let mut stmt = std::ptr::null_mut();
        let rc = unsafe { sqlite3_prepare_v2(self.0, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) };
        if rc != SQLITE_OK {
            return Err(self.error());
        }
        let row = Row(stmt);
        bind(stmt);
        loop {
            match unsafe { sqlite3_step(stmt) } {
                SQLITE_ROW => each(&row),
                SQLITE_DONE => return Ok(()),
                _ => return Err(self.error()),
            }
        }
    }

    #[cfg(test)]
    fn memory() -> Db {
        Self::open(":memory:", SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE).unwrap()
    }

    #[cfg(test)]
    fn exec(&self, sql: &str) {
        for statement in sql.split(';').filter(|s| !s.trim().is_empty()) {
            self.query(statement, None, |_| {}).unwrap();
        }
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.0) };
    }
}

impl Row {
    pub fn int(&self, column: i32) -> i64 {
        unsafe { sqlite3_column_int64(self.0, column) }
    }

    /// A text or blob column's bytes (empty for NULL).
    pub fn bytes(&self, column: i32) -> &[u8] {
        unsafe {
            let ptr = sqlite3_column_blob(self.0, column) as *const u8;
            let len = sqlite3_column_bytes(self.0, column);
            if ptr.is_null() || len <= 0 { &[] } else { std::slice::from_raw_parts(ptr, len as usize) }
        }
    }
}

impl Drop for Row {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rows_with_a_parameter() {
        let db = Db::memory();
        db.exec("CREATE TABLE t (n INTEGER, data BLOB); INSERT INTO t VALUES (1, 'one'), (2, X'00FF'), (3, NULL)");
        let mut rows = Vec::new();
        db.query("SELECT n, data FROM t WHERE n > ?1 ORDER BY n", Some(1), |r| rows.push((r.int(0), r.bytes(1).to_vec())))
            .unwrap();
        assert_eq!(rows, vec![(2, vec![0, 255]), (3, vec![])]);
    }

    #[test]
    fn binds_text() {
        let db = Db::memory();
        db.exec("CREATE TABLE t (url TEXT, title TEXT); INSERT INTO t VALUES ('https://a.com/', 'Café ünï'), ('https://b.com/', 'B')");
        let mut url = Vec::new();
        db.query_text("SELECT url FROM t WHERE title = ?1", "Café ünï", |r| url = r.bytes(0).to_vec()).unwrap();
        assert_eq!(url, b"https://a.com/");
    }

    #[test]
    fn bad_sql_is_an_error() {
        let db = Db::memory();
        assert!(db.query("SELECT nope FROM nowhere", None, |_| {}).unwrap_err().contains("no such table"));
    }

    #[test]
    fn opens_a_file_with_spaces_unlocked() {
        let dir = std::env::temp_dir().join(format!("island sqlite #{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("my db.sqlite");
        {
            let name = path.to_str().unwrap();
            let db = Db::open(name, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE).unwrap();
            db.exec("CREATE TABLE t (n INTEGER); INSERT INTO t VALUES (7)");
        }
        let mut n = 0;
        Db::open_unlocked(&path).unwrap().query("SELECT n FROM t", None, |r| n = r.int(0)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(n, 7);
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(Db::open_read_only(Path::new("Z:\\no\\such\\folder\\x.db")).is_err());
    }
}
