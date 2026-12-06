# 查號服務（見 identity.py）。在部署主機上建置與執行；只聽主機本機位址。
FROM python:3.12-slim
RUN pip install --no-cache-dir "telethon>=1.36,<2"
COPY identity.py /app/identity.py
ENV PYTHONUNBUFFERED=1 IDENTITY_DATA=/data
ENTRYPOINT ["python", "/app/identity.py"]
