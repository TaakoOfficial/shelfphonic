<?php
/**
 * WHMCS provisioning module for hosted Shelfphonic servers.
 *
 * It only asks the hosting controller (`python -m shelfhost serve`) to do things; it never
 * talks to Docker or to a customer's server itself.
 *
 * Server settings in WHMCS: the hostname (or IP address) and port of the controller, "Secure"
 * if it is behind TLS, and the controller's API token as the access hash or password.
 */

if (!defined('WHMCS')) {
    die('This file cannot be accessed directly');
}

function shelfphonic_MetaData()
{
    return [
        'DisplayName' => 'Shelfphonic',
        'APIVersion' => '1.1',
        'RequiresServer' => true,
        'DefaultNonSSLPort' => '8750',
        'DefaultSSLPort' => '443',
    ];
}

/** The order matters: WHMCS passes these as configoption1, configoption2 and so on. */
function shelfphonic_ConfigOptions()
{
    $entry = static function ($name, $help) {
        return ['FriendlyName' => $name, 'Type' => 'text', 'Size' => '10', 'Description' => $help];
    };

    return [
        'users' => $entry('Users', 'Accounts allowed. Empty is no limit.'),
        'libraries' => $entry('Libraries', 'Empty is no limit.'),
        'storage_gb' => $entry('Storage (GiB)', 'Empty is no limit.'),
        'transfer_gb' => $entry('Monthly transfer (GiB)', 'Empty is no limit.'),
        'rate_mbit' => $entry('Transfer rate (Mbit/s)', 'Shared by everyone on the server. Empty is no limit.'),
        'conversions' => $entry('Conversions at once', '0 turns conversion off. Empty is no limit.'),
        'memory_mb' => $entry('Memory (MB)', 'Empty is 1024.'),
        'node' => $entry('Node', 'Where new servers go. Empty picks the least full.'),
    ];
}

function shelfphonic_plan(array $params)
{
    $names = ['users', 'libraries', 'storage_gb', 'transfer_gb', 'rate_mbit', 'conversions', 'memory_mb'];
    $plan = [];
    foreach ($names as $index => $name) {
        $value = trim((string) ($params['configoption' . ($index + 1)] ?? ''));
        if ($value !== '') {
            $plan[$name] = $value;
        }
    }
    return $plan;
}

function shelfphonic_reference(array $params)
{
    return 'whmcs-' . (int) $params['serviceid'];
}

/**
 * One call to the controller. Returns the decoded answer and the status, and throws with
 * something a person can read when there is none or it is a refusal.
 */
function shelfphonic_call(array $params, $action, $method, $path, $body = null, array $accept = [])
{
    $host = trim((string) (($params['serverhostname'] ?? '') ?: ($params['serverip'] ?? '')));
    $token = trim((string) (($params['serveraccesshash'] ?? '') ?: ($params['serverpassword'] ?? '')));
    if ($host === '' || $token === '') {
        throw new RuntimeException('Give the server a hostname and the controller\'s token.');
    }
    $secure = !empty($params['serversecure']) && $params['serversecure'] !== 'off';
    $port = (int) ($params['serverport'] ?? 0) ?: ($secure ? 443 : 8750);
    $url = ($secure ? 'https' : 'http') . '://' . $host . ':' . $port . $path;

    $headers = ['Authorization: Bearer ' . $token, 'Accept: application/json'];
    $curl = curl_init($url);
    curl_setopt_array($curl, [
        CURLOPT_CUSTOMREQUEST => $method,
        CURLOPT_RETURNTRANSFER => true,
        CURLOPT_CONNECTTIMEOUT => 10,
        // Making a server waits for it to start.
        CURLOPT_TIMEOUT => 300,
        CURLOPT_FOLLOWLOCATION => false,
    ]);
    if ($body !== null) {
        $headers[] = 'Content-Type: application/json';
        curl_setopt($curl, CURLOPT_POSTFIELDS, json_encode((object) $body));
    }
    curl_setopt($curl, CURLOPT_HTTPHEADER, $headers);
    $raw = curl_exec($curl);
    $status = (int) curl_getinfo($curl, CURLINFO_RESPONSE_CODE);
    $problem = curl_error($curl);
    curl_close($curl);

    $answer = $raw === false ? null : json_decode($raw, true);
    // Neither the token nor a customer's setup code belongs in the module log.
    $secrets = [$token];
    if (is_array($answer) && !empty($answer['setup_token'])) {
        $secrets[] = $answer['setup_token'];
    }
    logModuleCall(
        'shelfphonic',
        $action,
        ['method' => $method, 'url' => $url, 'body' => $body],
        $raw === false ? $problem : $raw,
        $answer,
        $secrets
    );

    if ($raw === false) {
        throw new RuntimeException('The hosting controller can\'t be reached: ' . $problem);
    }
    if (($status < 200 || $status > 299) && !in_array($status, $accept, true)) {
        throw new RuntimeException($answer['error'] ?? ('The hosting controller answered ' . $status . '.'));
    }
    return [$answer, $status];
}

/** WHMCS wants the word "success", or else what went wrong. */
function shelfphonic_result(callable $work)
{
    try {
        $work();
        return 'success';
    } catch (Throwable $error) {
        return $error->getMessage();
    }
}

function shelfphonic_path(array $params, $action = '')
{
    return '/v1/instances/' . rawurlencode(shelfphonic_reference($params)) . $action;
}

function shelfphonic_CreateAccount(array $params)
{
    return shelfphonic_result(static function () use ($params) {
        $body = ['ref' => shelfphonic_reference($params), 'plan' => (object) shelfphonic_plan($params)];
        if (trim((string) ($params['domain'] ?? '')) !== '') {
            $body['domain'] = trim($params['domain']);
        }
        if (trim((string) ($params['configoption8'] ?? '')) !== '') {
            $body['node'] = trim($params['configoption8']);
        }
        shelfphonic_call($params, 'create', 'POST', '/v1/instances', $body);
    });
}

function shelfphonic_SuspendAccount(array $params)
{
    return shelfphonic_result(static function () use ($params) {
        // WHMCS's reason is a note for staff, and the server shows its message to anyone.
        shelfphonic_call($params, 'suspend', 'POST', shelfphonic_path($params, '/suspend'), []);
    });
}

function shelfphonic_UnsuspendAccount(array $params)
{
    return shelfphonic_result(static function () use ($params) {
        shelfphonic_call($params, 'unsuspend', 'POST', shelfphonic_path($params, '/reactivate'), []);
    });
}

/** Deletes the customer's server and its data. Asking again is not an error. */
function shelfphonic_TerminateAccount(array $params)
{
    return shelfphonic_result(static function () use ($params) {
        shelfphonic_call($params, 'terminate', 'DELETE', shelfphonic_path($params), null, [404]);
    });
}

function shelfphonic_ChangePackage(array $params)
{
    return shelfphonic_result(static function () use ($params) {
        $body = ['plan' => (object) shelfphonic_plan($params)];
        if (trim((string) ($params['domain'] ?? '')) !== '') {
            $body['domain'] = trim($params['domain']);
        }
        shelfphonic_call($params, 'change package', 'PUT', shelfphonic_path($params, '/plan'), $body);
    });
}

function shelfphonic_TestConnection(array $params)
{
    try {
        shelfphonic_call($params, 'test', 'GET', '/v1/ping');
        return ['success' => true, 'error' => ''];
    } catch (Throwable $error) {
        return ['success' => false, 'error' => $error->getMessage()];
    }
}

/** The address of the customer's server, and the code that creates its first account. */
function shelfphonic_ClientArea(array $params)
{
    $vars = ['url' => '', 'setupToken' => '', 'users' => null, 'problem' => ''];
    try {
        [$instance] = shelfphonic_call($params, 'client area', 'GET', shelfphonic_path($params));
        $vars['url'] = (string) ($instance['url'] ?? '');
        $vars['users'] = $instance['status']['usage']['users'] ?? null;
        // Once an account exists the code does nothing, so it is no longer shown.
        if ($vars['users'] === 0) {
            $vars['setupToken'] = (string) ($instance['setup_token'] ?? '');
        }
    } catch (Throwable $error) {
        // The details are in the module log; a customer is not shown them.
        $vars['problem'] = 'Your server\'s details are not available right now.';
    }
    return ['templatefile' => 'clientarea', 'vars' => $vars];
}
