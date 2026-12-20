"""Transcreve as definicoes de caixa dos modelos Java (MCP 9.19) para Rust.

Le os `ModelXxx.java` do cliente 1.8.9 e emite `crates/mc-client/src/models.rs`
com as caixas de cada modelo no espaco do modelo vanilla (y para baixo, origem
no ombro/pescoco).  O renderizador converte para o nosso espaco (y para cima,
pes no zero) na hora de desenhar.

    python tools/genmodels.py > crates/mc-client/src/models.rs
"""
import os
import re
import sys

MODEL_DIR = r"E:/Miinecraft/CoreMC/plugins/MCP-919/src/minecraft/net/minecraft/client/model"

# Modelos que o cliente desenha.  O nome e o da classe sem o prefixo "Model".
WANTED = [
    "Biped", "Zombie", "Skeleton", "ZombieVillager", "Villager", "Witch",
    "Creeper", "Spider", "Enderman", "IronGolem", "Slime", "MagmaCube",
    "Ghast", "Blaze", "Chicken", "Pig", "Cow", "Sheep1", "Sheep2", "Wolf",
    "Ocelot", "Rabbit", "Horse", "SnowMan", "Squid", "Bat", "Silverfish",
    "EnderMite", "Guardian", "Wither", "HumanoidHead",
]

# Argumentos extras dos construtores, alem do "modelSize".
EXTRA_ARGS = {
    "IronGolem": [-7.0],                # p_i46362_2_: altura em que o corpo assenta
    "Biped": [0.0, 64, 64],
    "Zombie": [0.0, 64, 64],
    "ZombieVillager": [0.0, True],
    "Skeleton": [0.0, True],
}

PARENT = {"ModelQuadruped": "Quadruped", "ModelBiped": "Biped"}


def strip_comments(src):
    src = re.sub(r"/\*.*?\*/", "", src, flags=re.S)
    return re.sub(r"//[^\n]*", "", src)


def num(expr, syms):
    """Avalia uma expressao numerica simples do Java."""
    e = expr.strip()
    e = e.replace("(float)", "").replace("(int)", "")
    e = re.sub(r"(\d)[fFdD](?![A-Za-z0-9_])", r"\1", e)
    # ternario  cond ? a : b
    m = re.fullmatch(r"(\w+)\s*\?\s*([^:]+):\s*(.+)", e)
    if m:
        cond = syms.get(m.group(1), 0)
        return num(m.group(2) if cond else m.group(3), syms)
    e = e.replace("true", "1").replace("false", "0")

    def rep(m):
        name = m.group(0)
        if name in syms:
            v = syms[name]
            return "(%r)" % (1.0 if v else 0.0) if isinstance(v, bool) else repr(float(v))
        return name

    e = re.sub(r"[A-Za-z_][A-Za-z0-9_]*", rep, e)
    e = re.sub(r"--", " - ", e)
    e = re.sub(r"\+\+", " + ", e)
    if not re.fullmatch(r"[0-9eE+\-*/.() ]+", e):
        raise ValueError("nao sei avaliar: %r" % expr)
    return float(eval(e))


class Part:
    def __init__(self, group):
        self.group = group
        self.uv = [0.0, 0.0]
        self.pivot = [0.0, 0.0, 0.0]
        self.mirror = False
        self.boxes = []  # (offset[3], size[3], uv[2], mirror)
        # Marcado quando o construtor cria um `new ModelRenderer` para o grupo
        # (descarta as caixas do pai) ou define o ponto de rotacao.
        self.replaced = False
        self.pivot_set = False


def parse_class(cls, args):
    path = os.path.join(MODEL_DIR, "Model%s.java" % cls)
    src = strip_comments(open(path, encoding="utf-8").read())

    ctors = []
    for m in re.finditer(r"(?:public|protected)\s+Model%s\s*\(([^)]*)\)\s*\{" % cls, src):
        start = m.end()
        depth, i = 1, start
        while depth:
            if src[i] == "{":
                depth += 1
            elif src[i] == "}":
                depth -= 1
            i += 1
        names = [p.split()[-1] for p in m.group(1).split(",") if p.strip()]
        ctors.append((names, src[start:i - 1]))
    if not ctors:
        raise SystemExit("sem construtor em %s" % cls)
    names, body = max(ctors, key=lambda c: len(c[1]))

    # Parametros: os que vieram de `super(...)`/da chamada usam o valor dado; os
    # que sobram sao o "padding" das caixas (0) ou um extra conhecido do modelo.
    syms = {}
    extra = EXTRA_ARGS.get(cls, [])
    for index, name in enumerate(names):
        if index < len(args):
            syms[name] = args[index]
        else:
            extra = EXTRA_ARGS.get(cls, [])
            pos = index - 1
            syms[name] = extra[pos] if 0 <= pos < len(extra) else 0.0

    parts, order, tex = {}, [], [64.0, 32.0]

    def part(group):
        if group not in parts:
            parts[group] = Part(group)
            order.append(group)
        return parts[group]

    for stmt in re.split(r";\s*\n", body + "\n"):
        s = " ".join(stmt.split())
        if not s or s.startswith("super") or s.startswith("this("):
            continue
        try:
            handle(s, syms, part, tex)
        except (ValueError, KeyError, IndexError):
            continue

    parent_name = re.search(r"extends\s+(\w+)", src)
    if parent_name and parent_name.group(1) in PARENT:
        m = re.search(r"super\s*\(([^)]*)\)\s*;", body)
        pargs = []
        if m:
            for a in m.group(1).split(","):
                try:
                    pargs.append(num(a, syms))
                except ValueError:
                    pargs.append(0.0)
        ptex, pparts, porder = parse_class(PARENT[parent_name.group(1)], pargs)
        if tex == [64.0, 32.0]:
            tex = ptex
        merged = []
        for g in porder:
            if g in parts:
                mine, base = parts[g], pparts[g]
                # `this.head = new ModelRenderer(...)` na subclasse descarta as
                # caixas do pai; sem isso, as caixas se somam (o modelo base
                # costuma criar o grupo e a subclasse so acrescentar detalhes).
                mine.boxes = ([] if mine.replaced else list(base.boxes)) + mine.boxes
                if not mine.pivot_set:
                    mine.pivot = base.pivot
                merged.append(g)
            else:
                parts[g] = pparts[g]
                merged.append(g)
        order = merged + [g for g in order if g not in merged]

    return tex, parts, order


ASSIGN = re.compile(
    r"^(?:(this)\.)?(\w+)\s*=\s*"
    r"\(?(?:new ModelRenderer\(this(?:,\s*(-?\d+)\s*,\s*(-?\d+))?\)?)?\)?"
    r"((?:\.setTextureSize\([^)]*\))?)$")
CALLS = re.compile(r"^((?:this\.)?\w+)((?:\.\w+\([^)]*\))+)$")
INC = re.compile(r"^(--|\+\+)(?:this\.)?(\w+)\.rotationPoint([XYZ])$")
ADDEQ = re.compile(r"^(?:this\.)?(\w+)\.rotationPoint([XYZ])\s*([+\-])=\s*([^;]+)$")


def handle(s, syms, part, tex):
    m = re.match(r"^(?:int|float|double|boolean)\s+(\w+)\s*=\s*(.+)$", s)
    if m:
        try:
            syms[m.group(1)] = num(m.group(2), syms)
        except ValueError:
            pass
        return

    m = ASSIGN.match(s)
    if m and ("new ModelRenderer" in s or s.startswith("this.")):
        name = m.group(2)
        p = part(name)
        p.boxes, p.pivot, p.mirror = [], [0.0, 0.0, 0.0], False
        p.replaced, p.pivot_set = True, False
        p.uv = [float(m.group(3) or 0), float(m.group(4) or 0)]
        if m.group(5).startswith(".setTextureSize"):
            w, h = s[s.index("setTextureSize(") + 15:s.index(")", s.index("setTextureSize("))].split(",")
            tex[0], tex[1] = num(w, syms), num(h, syms)
        return

    m = re.match(r"^this\.texture(Width|Height)\s*=\s*(\d+)$", s)
    if m:
        tex[0 if m.group(1) == "Width" else 1] = float(m.group(2))
        return

    m = re.match(r"^(?:this\.)?(\w+)\.mirror\s*=\s*true$", s)
    if m:
        part(m.group(1)).mirror = True
        return

    m = INC.match(s)
    if m:
        part(m.group(2)).pivot["XYZ".index(m.group(3))] += -1.0 if m.group(1) == "--" else 1.0
        part(m.group(2)).pivot_set = True
        return

    m = ADDEQ.match(s)
    if m:
        sign = 1.0 if m.group(3) == "+" else -1.0
        part(m.group(1)).pivot["XYZ".index(m.group(2))] += sign * num(m.group(4), syms)
        part(m.group(1)).pivot_set = True
        return

    calls = parse_calls(s)
    if calls:
        target, list_of_calls = calls
        # `setTextureOffset(u, v)` antes das caixas muda a origem da textura.
        for name, argtext in list_of_calls:
            if name not in ("addBox", "setRotationPoint", "setTextureSize", "setTextureOffset"):
                continue
            args = [num(x, syms) for x in split_args(argtext)] if argtext.strip() else []
            p = part(target)
            if name == "addBox":
                p.boxes.append((args[0:3], args[3:6], list(p.uv), p.mirror))
            elif name == "setRotationPoint":
                p.pivot = args[0:3]
                p.pivot_set = True
            elif name == "setTextureSize":
                tex[0], tex[1] = args[0], args[1]
            elif name == "setTextureOffset":
                p.uv = args[0:2]


def parse_calls(s):
    """`this.head.setTextureOffset(0, 0).addBox(...)` -> ("head", [...])"""
    m = re.match(r"^((?:this\.)?\w+)\.", s)
    if not m:
        return None
    target = m.group(1).replace("this.", "")
    out, i = [], m.end() - 1
    while i < len(s):
        if s[i] != ".":
            return None
        j = s.index("(", i) if "(" in s[i:] else -1
        if j < 0:
            return None
        name = s[i + 1:j]
        if not re.fullmatch(r"\w+", name):
            return None
        depth, k = 1, j + 1
        while k < len(s) and depth:
            if s[k] == "(":
                depth += 1
            elif s[k] == ")":
                depth -= 1
            k += 1
        out.append((name, s[j + 1:k - 1]))
        i = k
    return (target, out) if out else None


def split_args(text):
    depth, out, cur = 0, [], ""
    for ch in text:
        if ch == "," and depth == 0:
            out.append(cur)
            cur = ""
            continue
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        cur += ch
    out.append(cur)
    return [a for a in out if a.strip()]


def main():
    out = [
        "// Gerado por tools/genmodels.py a partir do MCP 9.19. Nao editar a mao.",
        "//",
        "// Cada caixa esta no espaco do modelo vanilla: y cresce para baixo, a origem",
        "// fica no ombro/pescoco e o ponto de rotacao do grupo e o eixo de giro.",
        "// `entities.rs` converte para o nosso espaco (y para cima, pes no zero).",
        "",
        "/// Uma caixa de um modelo.",
        "pub struct BoxDef {",
        "    /// Grupo de rotacao (`head`, `body`, `leg1`, ...).",
        "    pub group: &'static str,",
        "    /// Ponto de rotacao do grupo, no espaco do modelo.",
        "    pub pivot: [f32; 3],",
        "    /// Canto minimo da caixa, no espaco do modelo.",
        "    pub offset: [f32; 3],",
        "    pub size: [f32; 3],",
        "    /// Origem da textura (unwrap padrao do Minecraft).",
        "    pub uv: [f32; 2],",
        "    pub mirror: bool,",
        "}",
        "",
        "pub struct ModelDef {",
        "    pub name: &'static str,",
        "    pub tex: [f32; 2],",
        "    /// Coordenada y vanilla do ponto mais baixo do modelo (o chao).",
        "    pub foot: f32,",
        "    pub boxes: &'static [BoxDef],",
        "}",
        "",
        "pub static MODELS: &[ModelDef] = &[",
    ]

    for cls in WANTED:
        try:
            tex, parts, order = parse_class(cls, [])
        except Exception as exc:  # noqa: BLE001
            print("// %s: %s" % (cls, exc), file=sys.stderr)
            continue
        boxes, foot = [], -999.0
        for g in order:
            p = parts[g]
            for off, size, uv, mirror in p.boxes:
                boxes.append((g, p.pivot, off, size, uv, mirror))
                foot = max(foot, p.pivot[1] + off[1] + size[1])
        out.append("    ModelDef {")
        out.append('        name: "%s",' % cls.lower())
        out.append("        tex: [%s, %s]," % (fmt(tex[0]), fmt(tex[1])))
        out.append("        foot: %s," % fmt(foot))
        out.append("        boxes: &[")
        for g, pivot, off, size, uv, mirror in boxes:
            out.append(
                '            BoxDef { group: "%s", pivot: [%s, %s, %s], offset: [%s, %s, %s], '
                "size: [%s, %s, %s], uv: [%s, %s], mirror: %s },"
                % (g, *[fmt(v) for v in pivot], *[fmt(v) for v in off],
                   *[fmt(v) for v in size], *[fmt(v) for v in uv],
                   "true" if mirror else "false"))
        out.append("        ],")
        out.append("    },")
    out.append("];")
    out.append("")
    out.append("/// Procura um modelo pelo nome usado em `mob_appearance`.")
    out.append("pub fn model(name: &str) -> Option<&'static ModelDef> {")
    out.append("    MODELS.iter().find(|m| m.name == name)")
    out.append("}")
    sys.stdout.write("\n".join(out) + "\n")


def fmt(v):
    return "%d.0" % int(v) if v == int(v) else ("%.4f" % v).rstrip("0")


main()
