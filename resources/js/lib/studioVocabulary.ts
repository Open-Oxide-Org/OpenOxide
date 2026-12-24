/** Static words the Database Studio editor suggests. */

const words = (list: string) => list.trim().split(/\s+/);
const phrases = (list: string) =>
    list
        .split(',')
        .map((item) => item.trim())
        .filter(Boolean);

export const SQL_KEYWORDS = phrases(`
    SELECT, FROM, WHERE, AND, OR, NOT, IN, IS, NULL, LIKE, BETWEEN, EXISTS, AS, DISTINCT, ALL, ANY,
    JOIN, INNER JOIN, LEFT JOIN, RIGHT JOIN, FULL JOIN, CROSS JOIN, ON, USING,
    GROUP BY, ORDER BY, HAVING, LIMIT, OFFSET, ASC, DESC, UNION, UNION ALL, INTERSECT, EXCEPT,
    WITH, RECURSIVE, CASE, WHEN, THEN, ELSE, END, OVER, PARTITION BY, WINDOW, TRUE, FALSE,
    INSERT INTO, VALUES, UPDATE, SET, DELETE FROM, CREATE TABLE, CREATE INDEX, CREATE VIEW, ALTER TABLE,
    ADD COLUMN, DROP TABLE, DROP COLUMN, TRUNCATE TABLE, PRIMARY KEY, FOREIGN KEY, REFERENCES, UNIQUE,
    DEFAULT, CHECK, CONSTRAINT, IF EXISTS, IF NOT EXISTS, EXPLAIN
`);

export const DIALECT_KEYWORDS: Record<string, string[]> = {
    mysql: phrases(
        'SHOW TABLES, SHOW DATABASES, SHOW COLUMNS FROM, SHOW CREATE TABLE, SHOW INDEX FROM, SHOW PROCESSLIST, SHOW VARIABLES, SHOW STATUS, DESCRIBE, ON DUPLICATE KEY UPDATE, AUTO_INCREMENT, REGEXP, STRAIGHT_JOIN',
    ),
    postgres: phrases(
        'SHOW, ILIKE, RETURNING, ON CONFLICT, DO UPDATE, DO NOTHING, DISTINCT ON, LATERAL, FILTER, NULLS FIRST, NULLS LAST, SIMILAR TO',
    ),
    libsql: phrases('PRAGMA, RETURNING, ON CONFLICT, GLOB, AUTOINCREMENT, WITHOUT ROWID'),
};

export const SQL_TYPES: Record<string, string[]> = {
    mysql: words(
        'INT BIGINT SMALLINT TINYINT DECIMAL FLOAT DOUBLE BOOLEAN CHAR VARCHAR TEXT LONGTEXT BLOB DATE DATETIME TIMESTAMP TIME JSON ENUM BINARY VARBINARY UNSIGNED SIGNED',
    ),
    postgres: words(
        'INTEGER BIGINT SMALLINT SERIAL BIGSERIAL NUMERIC REAL BOOLEAN CHAR VARCHAR TEXT BYTEA DATE TIMESTAMP TIMESTAMPTZ TIME INTERVAL JSON JSONB UUID INET',
    ),
    libsql: words('INTEGER REAL TEXT BLOB NUMERIC BOOLEAN DATE DATETIME'),
};

const COMMON_FUNCTIONS = words(
    'COUNT SUM AVG MIN MAX COALESCE NULLIF CAST LOWER UPPER LENGTH TRIM LTRIM RTRIM REPLACE SUBSTR ABS ROUND ROW_NUMBER RANK DENSE_RANK LAG LEAD FIRST_VALUE LAST_VALUE',
);

export const SQL_FUNCTIONS: Record<string, string[]> = {
    mysql: [
        ...COMMON_FUNCTIONS,
        ...words(
            'CONCAT CONCAT_WS GROUP_CONCAT SUBSTRING CHAR_LENGTH LEFT RIGHT LOCATE CEIL FLOOR MOD IF IFNULL NOW CURDATE CURTIME DATE_FORMAT DATE_ADD DATE_SUB DATEDIFF UNIX_TIMESTAMP FROM_UNIXTIME YEAR MONTH DAY JSON_EXTRACT JSON_UNQUOTE JSON_OBJECT JSON_ARRAY DATABASE VERSION USER LAST_INSERT_ID UUID MD5 SHA2',
        ),
    ],
    postgres: [
        ...COMMON_FUNCTIONS,
        ...words(
            'CONCAT SUBSTRING POSITION SPLIT_PART STRING_AGG ARRAY_AGG JSON_AGG JSONB_AGG JSONB_BUILD_OBJECT TO_CHAR TO_TIMESTAMP DATE_TRUNC EXTRACT AGE NOW GREATEST LEAST CEIL FLOOR REGEXP_REPLACE GENERATE_SERIES UNNEST PG_SIZE_PRETTY PG_DATABASE_SIZE PG_TOTAL_RELATION_SIZE CURRENT_DATABASE VERSION GEN_RANDOM_UUID MD5',
        ),
    ],
    libsql: [
        ...COMMON_FUNCTIONS,
        ...words(
            'IFNULL IIF INSTR PRINTF GROUP_CONCAT RANDOM HEX QUOTE TYPEOF DATE TIME DATETIME JULIANDAY STRFTIME UNIXEPOCH JSON JSON_EXTRACT JSON_OBJECT JSON_ARRAY SQLITE_VERSION',
        ),
    ],
};

export const SYSTEM_TABLES: Record<string, Record<string, string[]>> = {
    mysql: {
        information_schema: words(
            'CHARACTER_SETS COLLATIONS COLUMNS ENGINES EVENTS KEY_COLUMN_USAGE PARTITIONS PROCESSLIST REFERENTIAL_CONSTRAINTS ROUTINES SCHEMATA STATISTICS TABLES TABLE_CONSTRAINTS TRIGGERS USER_PRIVILEGES VIEWS',
        ),
    },
    postgres: {
        information_schema: words(
            'columns key_column_usage referential_constraints routines schemata table_constraints tables triggers views',
        ),
        pg_catalog: words(
            'pg_class pg_database pg_indexes pg_locks pg_roles pg_settings pg_stat_activity pg_stat_user_tables pg_tables pg_views',
        ),
    },
    libsql: {},
};

export const MONGO_COMMANDS = words(
    'find aggregate count distinct insert update delete findAndModify listCollections listIndexes dbStats collStats buildInfo serverStatus ping explain createIndexes drop',
);

export const MONGO_KEYS = words(
    'filter projection sort limit skip pipeline documents updates deletes q u multi upsert key query $db collation hint batchSize maxTimeMS cursor let comment allowDiskUse ordered indexes name unique',
);

/** Keys whose string value names a collection. */
export const MONGO_COLLECTION_KEYS = new Set(
    words('find aggregate count distinct insert update delete findAndModify listIndexes collStats drop from'),
);

export const MONGO_OPERATORS: [string, string][] = (
    [
        ['query', '$eq $ne $gt $gte $lt $lte $in $nin $and $or $not $nor $exists $type $expr $mod $regex $options'],
        ['array', '$elemMatch $size $all $slice $filter $map $arrayElemAt'],
        [
            'stage',
            '$match $group $project $sort $limit $skip $lookup $unwind $addFields $count $facet $bucket $replaceRoot $sample $unionWith $sortByCount',
        ],
        ['update', '$set $unset $inc $mul $rename $push $pull $addToSet $pop $currentDate $setOnInsert $min $max'],
        ['expression', '$sum $avg $first $last $concat $cond $ifNull $toString $toInt $dateToString $multiply $add'],
    ] as const
).flatMap(([kind, list]) => words(list).map((name): [string, string] => [name, kind]));

/** `keys` says which arguments are key names: the first, every one, every other one, or the second. */
export interface RedisCommand {
    name: string;
    signature: string;
    info: string;
    keys: 'first' | 'all' | 'pairs' | 'second' | 'none';
}

const redis = (name: string, signature: string, info: string, keys: RedisCommand['keys'] = 'first'): RedisCommand => ({
    name,
    signature,
    info,
    keys,
});

export const REDIS_COMMANDS: RedisCommand[] = [
    redis('GET', 'key', 'Get a string value'),
    redis('SET', 'key value [EX s] [NX|XX]', 'Set a string value'),
    redis('SETEX', 'key seconds value', 'Set a value with an expiry'),
    redis('SETNX', 'key value', 'Set only if the key is missing'),
    redis('MGET', 'key [key …]', 'Get several values', 'all'),
    redis('MSET', 'key value [key value …]', 'Set several values', 'pairs'),
    redis('GETRANGE', 'key start end', 'Part of a string'),
    redis('APPEND', 'key value', 'Append to a string'),
    redis('STRLEN', 'key', 'Length of a string'),
    redis('INCR', 'key', 'Add one'),
    redis('DECR', 'key', 'Subtract one'),
    redis('INCRBY', 'key increment', 'Add an integer'),
    redis('DECRBY', 'key decrement', 'Subtract an integer'),
    redis('DEL', 'key [key …]', 'Delete keys', 'all'),
    redis('UNLINK', 'key [key …]', 'Delete keys in the background', 'all'),
    redis('EXISTS', 'key [key …]', 'Count keys that exist', 'all'),
    redis('EXPIRE', 'key seconds', 'Set a time to live'),
    redis('EXPIREAT', 'key unix-time', 'Expire at a time'),
    redis('TTL', 'key', 'Seconds left to live'),
    redis('PTTL', 'key', 'Milliseconds left to live'),
    redis('PERSIST', 'key', 'Remove the expiry'),
    redis('TYPE', 'key', 'Type of a key'),
    redis('RENAME', 'key newkey', 'Rename a key'),
    redis('DUMP', 'key', 'Serialized value'),
    redis('KEYS', 'pattern', 'All matching keys (blocks the server)', 'none'),
    redis('SCAN', 'cursor [MATCH p] [COUNT n]', 'Iterate keys', 'none'),
    redis('HGET', 'key field', 'Get a hash field'),
    redis('HSET', 'key field value [field value …]', 'Set hash fields'),
    redis('HMGET', 'key field [field …]', 'Get several hash fields'),
    redis('HGETALL', 'key', 'All fields and values'),
    redis('HDEL', 'key field [field …]', 'Delete hash fields'),
    redis('HKEYS', 'key', 'Field names'),
    redis('HVALS', 'key', 'Field values'),
    redis('HLEN', 'key', 'Number of fields'),
    redis('HEXISTS', 'key field', 'Whether a field exists'),
    redis('HSCAN', 'key cursor [COUNT n]', 'Iterate hash fields'),
    redis('LPUSH', 'key element [element …]', 'Push to the head'),
    redis('RPUSH', 'key element [element …]', 'Push to the tail'),
    redis('LPOP', 'key [count]', 'Pop from the head'),
    redis('RPOP', 'key [count]', 'Pop from the tail'),
    redis('LRANGE', 'key start stop', 'Elements in a range'),
    redis('LLEN', 'key', 'List length'),
    redis('LINDEX', 'key index', 'Element at an index'),
    redis('SADD', 'key member [member …]', 'Add set members'),
    redis('SREM', 'key member [member …]', 'Remove set members'),
    redis('SMEMBERS', 'key', 'All members'),
    redis('SISMEMBER', 'key member', 'Whether a member exists'),
    redis('SCARD', 'key', 'Set size'),
    redis('SSCAN', 'key cursor [COUNT n]', 'Iterate set members'),
    redis('SINTER', 'key [key …]', 'Intersect sets', 'all'),
    redis('SDIFF', 'key [key …]', 'Subtract sets', 'all'),
    redis('ZADD', 'key score member [score member …]', 'Add sorted set members'),
    redis('ZRANGE', 'key start stop [WITHSCORES]', 'Members by rank'),
    redis('ZREVRANGE', 'key start stop [WITHSCORES]', 'Members by rank, highest first'),
    redis('ZREM', 'key member [member …]', 'Remove members'),
    redis('ZCARD', 'key', 'Sorted set size'),
    redis('ZSCORE', 'key member', 'Score of a member'),
    redis('ZSCAN', 'key cursor [COUNT n]', 'Iterate sorted set members'),
    redis('XRANGE', 'key start end [COUNT n]', 'Stream entries'),
    redis('XLEN', 'key', 'Stream length'),
    redis('PING', '[message]', 'Check the connection', 'none'),
    redis('ECHO', 'message', 'Echo a message', 'none'),
    redis('INFO', '[section]', 'Server statistics', 'none'),
    redis('DBSIZE', '', 'Number of keys', 'none'),
    redis('RANDOMKEY', '', 'Any key', 'none'),
    redis('CONFIG GET', 'parameter', 'Read configuration', 'none'),
    redis('MEMORY USAGE', 'key [SAMPLES n]', 'Bytes used by a key', 'second'),
    redis('MEMORY STATS', '', 'Memory breakdown', 'none'),
    redis('CLIENT LIST', '', 'Connected clients', 'none'),
    redis('SLOWLOG GET', '[count]', 'Slow commands', 'none'),
];
