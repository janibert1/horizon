#!/usr/bin/env python3
"""Regenerate synthetic stdlib-only Java serialization fixtures; no game/server code."""
import argparse
from pathlib import Path
import subprocess
import tempfile

SOURCE = 'import java.io.*;\nimport java.nio.file.*;\nimport java.util.*;\nclass LegacyFixture {\n  enum DyeColor { BLUE }\n  static ArrayList<Object> list(Object... values) { return new ArrayList<>(Arrays.asList(values)); }\n  static void save(String dir,String name,Object o) throws Exception {\n    try(var out=new ObjectOutputStream(Files.newOutputStream(Path.of(dir,name)))) { out.writeObject(o); }\n  }\n  public static void main(String[] args) throws Exception {\n    var meta=new LinkedHashMap<String,Object>();\n    meta.put("meta-type","UNSPECIFIC");meta.put("display-name","{\\"text\\":\\"Blade 🌟\\",\\"color\\":\\"gold\\"}");\n    meta.put("enchants",new LinkedHashMap<>(Map.of("DAMAGE_ALL",3)));meta.put("Damage",7);meta.put("Unbreakable",true);\n    save(args[0],"item-meta.bin",list(list(meta)));\n    meta.put("internal","opaque");save(args[0],"unknown-item.bin",list(list(meta)));\n    save(args[0],"sheep.bin",list(list(0,false,true,true,null),list(),list(true,DyeColor.BLUE),true,"Fixture sheep",list(list("minecraft:generic.max_health",8.0,list())),list(false,false)));\n    save(args[0],"command-block.bin",list("say fixture"));\n    var contents=new HashMap<Integer,Object>();\n    contents.put(0,new LinkedHashMap<>(Map.of("type","PAPER","amount",5)));\n    contents.put(1,list());\n    save(args[0],"shulker.bin",list(contents));\n    var cycle=new ArrayList<>();cycle.add(cycle);save(args[0],"cycle.bin",cycle);\n  }\n}\n'

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--java", default="java")
    args = parser.parse_args()
    args.destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="coreprotect-fixtures-") as scratch:
        source = Path(scratch) / "LegacyFixture.java"
        source.write_text(SOURCE)
        subprocess.run([args.java, str(source), str(args.destination.resolve())], check=True)

if __name__ == "__main__":
    main()
