import time

import typer
from docker.models.containers import Container
from vespa.application import Vespa
from vespa.deployment import VespaDocker
from vespa.package import sample_package

from scripts import eprint

DEFAULT_CONTAINER_NAME = "sample"

main = typer.Typer()


def wait_running(container: Container, max_wait: int = 60) -> None:
    """Waits for Docker to report the container running, as a (re)start can return
    before it is, failing the commands run in it."""
    deadline = time.monotonic() + max_wait
    while True:
        container.reload()
        if container.status == "running":
            return
        if container.status in ("exited", "dead") or time.monotonic() > deadline:
            logs = container.logs(tail=20).decode(errors="replace")
            raise RuntimeError(
                f"Container {container.name} is {container.status}, last logs:\n{logs}"
            )
        time.sleep(1)


@main.command()
def load(
    name: str = DEFAULT_CONTAINER_NAME,
    restart: bool = False,
) -> Vespa:
    try:
        eprint(f"> Loading {name} Vespa container")
        container = VespaDocker.from_container_name_or_id(name)

        if docker_container := container.container:
            stopped = docker_container.status != "running"
            if restart:
                docker_container.restart()
            elif stopped:
                eprint(f"> Starting the stopped {name} Vespa container")
                docker_container.start()
            if restart or stopped:
                wait_running(docker_container)
                container.start_services()

        return Vespa(
            url=container.url,
            port=container.local_port,
            application_package=sample_package,
        )
    except ValueError:
        eprint(f"> Vespa container {name} not found, creating new")
        container = VespaDocker()
        if name != DEFAULT_CONTAINER_NAME and container.container:
            # TODO: check if this works
            container.container.rename(name)
        return container.deploy(sample_package)


if __name__ == "__main__":
    main()
