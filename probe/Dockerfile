# Test tool for the security qualification (tools/oq.py): MQTT, OPC UA and TCP probes, run with
# `docker run --network container:<service>` so it sees exactly what that service's container can reach.
FROM python:3.12-slim
COPY --from=ghcr.io/astral-sh/uv:0.9 /uv /bin/uv
RUN uv pip install --system --no-cache paho-mqtt==2.1.0 asyncua==3.0.0
COPY probe.py /probe.py
ENTRYPOINT ["python", "/probe.py"]
