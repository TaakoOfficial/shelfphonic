<?php
/**
 * Calls one function of the module the way WHMCS would, with only the two things the module
 * takes from WHMCS stood in: the WHMCS constant and logModuleCall.
 *
 *     php whmcs_call.php CreateAccount '{"serviceid": 1, ...}'
 */

error_reporting(E_ALL);
set_error_handler(static function ($severity, $message, $file, $line) {
    if (error_reporting() & $severity) {
        throw new ErrorException($message, 0, $severity, $file, $line);
    }
    return true;
});

define('WHMCS', true);

$GLOBALS['log'] = [];

/** Masks the given values, as WHMCS does with the last argument. */
function logModuleCall($module, $action, $request, $response, $processed = '', $mask = [])
{
    $entry = print_r([$module, $action, $request, $response, $processed], true);
    foreach ($mask as $secret) {
        $entry = str_replace($secret, '***', $entry);
    }
    $GLOBALS['log'][] = $entry;
}

require '/whmcs/modules/servers/shelfphonic/shelfphonic.php';

$function = 'shelfphonic_' . $argv[1];
$result = $function(json_decode($argv[2], true));
echo json_encode(['result' => $result, 'log' => implode("\n", $GLOBALS['log'])]);
