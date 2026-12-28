# KiCad 10 and kicad-agent in one container:
#   docker build -t kicad-agent --build-arg FILE=kicad-agent-linux-x86_64 .
#   docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:$PWD" -w "$PWD" kicad-agent check "{\"project\":\"$PWD\"}"
FROM kicad/kicad:10.0.9
ARG FILE=kicad-agent-linux-x86_64
COPY --chmod=755 ${FILE} /usr/local/bin/kicad-agent
# Any user may write its settings and its cache here.
ENV HOME=/tmp KICAD_AGENT_CACHE=/tmp/kicad-agent
ENTRYPOINT ["kicad-agent"]
