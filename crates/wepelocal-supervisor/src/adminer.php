<?php
const WL_DB = '__WL_SITE__';
const WL_SERVER = '127.0.0.1:__WL_DB_PORT__';
const WL_ORIGIN = 'http://127.0.0.1:__WL_HTTP_PORT__';

header('Referrer-Policy: no-referrer');
header('X-Frame-Options: DENY');
unset($_COOKIE['adminer_permanent']);
if (isset($_SERVER['HTTP_ORIGIN']) && $_SERVER['HTTP_ORIGIN'] !== WL_ORIGIN) {
    http_response_code(403);
    exit;
}
if (isset($_POST['auth'])) {
    $auth = $_POST['auth'];
    if (!is_array($auth) || ($auth['driver'] ?? null) !== 'server'
        || ($auth['server'] ?? null) !== WL_SERVER || ($auth['username'] ?? null) !== WL_DB
        || ($auth['db'] ?? null) !== WL_DB || !is_string($auth['password'] ?? null)) {
        http_response_code(403);
        exit;
    }
    unset($_POST['auth']['permanent']);
}
if (isset($_GET['ext']) || (isset($_GET['server']) && $_GET['server'] !== WL_SERVER)
    || (isset($_GET['username']) && $_GET['username'] !== WL_DB)
    || (isset($_GET['db']) && $_GET['db'] !== WL_DB)) {
    http_response_code(403);
    exit;
}

function adminer_object() {
    return new class extends \Adminer\Adminer {
        function credentials() {
            if (\Adminer\DRIVER !== 'server' || \Adminer\SERVER !== WL_SERVER
                || ($_GET['username'] ?? '') !== WL_DB) {
                http_response_code(403);
                exit;
            }
            return [WL_SERVER, WL_DB, \Adminer\get_password()];
        }
        function database() { return WL_DB; }
        function databases($flush = true) { return [WL_DB]; }
        function login($login, #[\SensitiveParameter] $password) {
            return $login === WL_DB && parent::login($login, $password);
        }
        function loginFormField($name, $label, $input) {
            $fixed = ['driver' => 'server', 'server' => WL_SERVER, 'username' => WL_DB, 'db' => WL_DB];
            if (!isset($fixed[$name])) return parent::loginFormField($name, $label, $input);
            $value = htmlspecialchars($fixed[$name], ENT_QUOTES, 'UTF-8');
            return $label . "<input type='hidden' name='auth[$name]' value='$value'>$value\n";
        }
    };
}
require dirname(__DIR__) . '/adminer.php';
