"""The command line. Run from the hosting folder: python -m shelfhost --help"""

import argparse
import json
import logging
import os
import sys

from . import HostingError
from .api import server
from .service import LIMITS, RESOURCES, Service


def ports(text):
    first, _, last = text.partition("-")
    return int(first), int(last or first)


def plan_of(args):
    return {name: getattr(args, name) for name in (*LIMITS, *RESOURCES) if getattr(args, name) is not None}


def parser():
    top = argparse.ArgumentParser(prog="shelfhost", description="One Shelfphonic server per customer.")
    top.add_argument("--home", help="where the inventory is kept (SHELFHOST_HOME, ~/.shelfhost)")
    top.add_argument("--image", help="the server image (SHELFHOST_IMAGE, shelfphonic:latest)")
    commands = top.add_subparsers(dest="command", required=True)

    def command(name, help_text, instance=False):
        made = commands.add_parser(name, help=help_text)
        if instance:
            made.add_argument("id")
        return made

    def plan_options(made):
        for name in (*LIMITS, *RESOURCES):
            made.add_argument(f"--{name.replace('_', '-')}", dest=name, help="empty takes the limit away")

    node = command("node-add", "register a Docker host")
    node.add_argument("name")
    node.add_argument("--context", default="", help="a docker context; empty is this machine")
    node.add_argument("--address", default="127.0.0.1", help="where this tool reaches its instances")
    node.add_argument("--bind", default="127.0.0.1", help="the address instances are published on")
    node.add_argument("--ports", type=ports, default=(20000, 20999), help="such as 20000-20999")
    node.add_argument("--prefix", default="sp-", help="starts the name of everything made there")
    node.add_argument("--no-tls", action="store_true", help="the proxy serves domains without TLS")
    command("node-list", "the nodes and how full they are")
    command("node-remove", "forget an empty node").add_argument("name")

    proxy = command("proxy-up", "start the web server for custom domains on a node")
    proxy.add_argument("node")
    proxy.add_argument("--bind", default="0.0.0.0")
    proxy.add_argument("--http-port", type=int, default=80)
    proxy.add_argument("--https-port", type=int, default=443)

    create = command("create", "provision an instance")
    create.add_argument("id", nargs="?")
    create.add_argument("--ref", help="the order it belongs to; repeating it is safe")
    create.add_argument("--node")
    create.add_argument("--domain")
    plan_options(create)

    plan_options(command("plan", "change limits", instance=True))
    command("suspend", "stop it serving, keeping everything", instance=True).add_argument("--message")
    command("reactivate", "undo suspend", instance=True)
    brand = command("brand", "set its name, colour, support address and logo", instance=True)
    brand.add_argument("--name")
    brand.add_argument("--accent", help="such as #2f6f4f")
    brand.add_argument("--support-url")
    brand.add_argument("--logo", help="a PNG or JPEG file")
    brand.add_argument("--remove-logo", action="store_true")
    domain = command("domain", "set or remove its domain", instance=True)
    domain.add_argument("domain", nargs="?", default="")
    command("backup", "take and fetch a database backup", instance=True).add_argument("--out", default=".")
    upgrade = command("upgrade", "put an instance on another image, after a backup", instance=True)
    upgrade.add_argument("new_image", metavar="IMAGE")
    upgrade.add_argument("--backup-to", required=True)
    command("status", "ask each instance how it is").add_argument("id", nargs="?")
    command("list", "the inventory")
    command("show", "one instance, with its setup token", instance=True)
    move = command("migrate", "move an instance to another node", instance=True)
    move.add_argument("node")
    move.add_argument("--remove-source", action="store_true", help="delete the old data once moved")
    command("purge", "delete data a move left on an old node", instance=True).add_argument("node")
    end = command("terminate", "remove an instance and its data", instance=True)
    end.add_argument("--keep-data", action="store_true")
    end.add_argument("--backup-to", help="fetch a last database backup into this folder first")
    serve = command("serve", "answer a billing system (SHELFHOST_API_TOKEN)")
    serve.add_argument("--address", default="127.0.0.1")
    serve.add_argument("--port", type=int, default=8750)
    return top


def run(args):
    service = Service(args.home, args.image)
    match args.command:
        case "node-add":
            service.add_node(args.name, context=args.context, address=args.address, bind=args.bind,
                             ports=args.ports, prefix=args.prefix, tls=not args.no_tls)
        case "node-list":
            return service.inventory.nodes()
        case "node-remove":
            service.inventory.remove_node(args.name)
        case "proxy-up":
            service.proxy_up(args.node, args.bind, args.http_port, args.https_port)
        case "create":
            return service.create(args.id, ref=args.ref, node=args.node, plan=plan_of(args),
                                  domain=args.domain)
        case "plan":
            return service.set_plan(args.id, plan_of(args))
        case "suspend":
            service.suspend(args.id, args.message)
        case "reactivate":
            service.reactivate(args.id)
        case "brand":
            return service.brand(args.id, args.name, args.accent, args.support_url, args.logo,
                                 args.remove_logo)
        case "domain":
            return service.set_domain(args.id, args.domain)
        case "backup":
            return {"file": str(service.backup(args.id, args.out))}
        case "upgrade":
            return service.upgrade(args.id, args.new_image, args.backup_to)
        case "status":
            return service.status(args.id)
        case "list":
            return [service.describe(i) for i in service.inventory.instances()]
        case "show":
            return service.describe(service.inventory.get(args.id), secrets_too=True)
        case "migrate":
            return service.migrate(args.id, args.node, args.remove_source)
        case "purge":
            service.purge(args.id, args.node)
        case "terminate":
            service.terminate(args.id, args.keep_data, args.backup_to)
        case "serve":
            logging.basicConfig(level=logging.INFO, format="%(asctime)s %(message)s")
            token = os.environ.get("SHELFHOST_API_TOKEN", "")
            with server(service, token, args.address, args.port) as running:
                logging.getLogger("shelfhost").info("listening on %s:%s", args.address, args.port)
                running.serve_forever()


def main():
    args = parser().parse_args()
    try:
        result = run(args)
    except HostingError as error:
        print(f"shelfhost: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    if result is not None:
        print(json.dumps(result, indent=2))
    return 0


sys.exit(main())
