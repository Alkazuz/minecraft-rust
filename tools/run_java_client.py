"""Launches the MCP-decompiled 1.8.9 client with extra game arguments.

MCP's own startclient.py cannot pass arguments through to Minecraft, so this
reproduces its command line and appends the arguments we need (for example
--server/--port to join a test server directly).
"""
import os
import subprocess
import sys

MCP = r"E:\Miinecraft\CoreMC\plugins\MCP-919"
sys.path.insert(0, os.path.join(MCP, "runtime"))
os.chdir(MCP)  # mcp.cfg and jars/ are resolved from here

import commands  # noqa: E402  (needs the runtime directory on the path)

extra = " ".join(sys.argv[1:])
instance = commands.Commands(os.path.join(MCP, "conf", "mcp.cfg"))
classpath = [instance.binclient, instance.srcclient] + instance.cpathclient
classpath = os.pathsep.join(os.path.join("..", p) for p in classpath)
natives = os.path.join("..", instance.dirnatives)
cmd = instance.cmdstartclt.format(
    classpath=classpath, natives=natives, mainclass="Start", extraargs=extra
)
cmd = cmd + " " + extra
print(cmd)
sys.stdout.flush()
os.chdir(os.path.join(MCP, "jars"))
subprocess.call(cmd, shell=False)
